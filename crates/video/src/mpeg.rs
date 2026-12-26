//! OS の機能を使わない、MPEG-1 と MPEG-2 の復号。

use std::io::{self, BufReader, Read, Seek, SeekFrom};

use krkrz_audio::{Decoder, LoopInfo, Track};
use krkrz_core::platform::{VideoDecoder, VideoInfo};
use krkrz_graphics::Bitmap;
use plmpeg::DecodeStatus;

use crate::{
    ahead::Ahead,
    mpeg2::{self, Mpeg2},
    shared::SharedReader,
    yuv::{self, BT601, Planes},
};

type Result<T> = std::result::Result<T, String>;

const PACK_START: u32 = 0x1ba;
const SEQUENCE_START: [u8; 4] = [0, 0, 1, 0xb3];
const PICTURE_START: [u8; 4] = [0, 0, 1, 0];
/// MPEG-2 では、最初の見出しの後に必ずこれがある。
const EXTENSION_START: [u8; 4] = [0, 0, 1, 0xb5];
/// 復号を始めるのに要る見出しの、最大の長さ。
const HEADERS: u64 = 256;
const END: u32 = 0x1b9;
const FIRST_AUDIO: u32 = 0x1c0;
const FIRST_VIDEO: u32 = 0x1e0;
/// 時刻の単位。1 秒あたり。
const CLOCK: u64 = 90_000;

/// ファイルの中に分かれて入っている、ひと続きのデータの一部。
#[derive(Clone, Copy)]
struct Part {
    /// ファイルの中での位置。
    offset: u64,
    /// つなげたときの位置。
    start: u64,
    length: u64,
    time: Option<u64>,
}

/// 映像か音声だけを、つなげて読む。
#[derive(Clone)]
struct Stream {
    source: SharedReader,
    parts: Vec<Part>,
    position: u64,
}

impl Stream {
    fn new(source: &SharedReader) -> Self {
        Self {
            source: source.clone(),
            parts: Vec::new(),
            position: 0,
        }
    }

    fn length(&self) -> u64 {
        self.parts.last().map_or(0, |part| part.start + part.length)
    }

    fn add(&mut self, offset: u64, length: u64, time: Option<u64>) {
        self.parts.push(Part {
            offset,
            start: self.length(),
            length,
            time,
        });
    }

    /// 今の位置を含む部分。
    fn part(&self) -> Option<&Part> {
        let index = self
            .parts
            .partition_point(|part| part.start + part.length <= self.position);
        self.parts.get(index)
    }
}

impl Read for Stream {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let Some(part) = self.part() else {
            return Ok(0);
        };
        let skipped = self.position - part.start;
        let count = output.len().min((part.length - skipped) as usize);
        self.source.seek(SeekFrom::Start(part.offset + skipped))?;
        let count = self.source.read(&mut output[..count])?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for Stream {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let (base, distance) = match target {
            SeekFrom::Start(position) => (position, 0),
            SeekFrom::Current(distance) => (self.position, distance),
            SeekFrom::End(distance) => (self.length(), distance),
        };
        self.position = base
            .checked_add_signed(distance)
            .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

/// 33 ビットの時刻を読む。
fn time_of(bytes: &[u8]) -> Option<u64> {
    let [a, b, c, d, e] = *bytes.first_chunk()?;
    let [a, b, c, d, e] = [a, b, c, d, e].map(u64::from);
    Some((a >> 1 & 7) << 30 | b << 22 | (c >> 1) << 15 | d << 7 | e >> 1)
}

/// 見出しの長さと、時刻。
fn packet_header(bytes: &[u8]) -> (usize, Option<u64>) {
    let at = |index: usize| bytes.get(index).copied().unwrap_or(0);
    // MPEG-2 の書き方。
    if at(0) & 0xc0 == 0x80 {
        return (
            3 + usize::from(at(2)),
            (at(1) & 0x80 != 0).then(|| time_of(&bytes[3..])).flatten(),
        );
    }
    let mut index = bytes.iter().take_while(|byte| **byte == 0xff).count();
    if at(index) & 0xc0 == 0x40 {
        index += 2;
    }
    match at(index) & 0xf0 {
        0x20 => (index + 5, time_of(&bytes[index..])),
        0x30 => (index + 10, time_of(&bytes[index..])),
        _ => (index + 1, None),
    }
}

/// 映像と音声の、それぞれの場所を調べる。
fn find_streams(source: &SharedReader) -> io::Result<(Stream, Stream)> {
    const MAX_HEADER: usize = 64;
    let (mut video, mut audio) = (Stream::new(source), Stream::new(source));
    let mut reader = source.clone();
    let size = reader.seek(SeekFrom::End(0))?;
    let mut reader = BufReader::with_capacity(1 << 18, reader);
    reader.seek(SeekFrom::Start(0))?;
    let mut code = [0; 4];
    reader.read_exact(&mut code)?;
    if code == SEQUENCE_START {
        video.add(0, size, None);
        return Ok((video, audio));
    }
    if u32::from_be_bytes(code) != PACK_START {
        return Err(io::Error::other("MPEG の動画ではありません"));
    }
    loop {
        let kind = u32::from_be_bytes(code);
        if kind == END {
            break;
        }
        if kind > PACK_START && kind < 0x200 {
            let mut length = [0; 2];
            if reader.read_exact(&mut length).is_err() {
                break;
            }
            let length = usize::from(u16::from_be_bytes(length));
            let offset = reader.stream_position()?;
            let stream = match kind {
                FIRST_VIDEO => Some(&mut video),
                FIRST_AUDIO => Some(&mut audio),
                _ => None,
            };
            let mut consumed = 0;
            if let Some(stream) = stream {
                let mut bytes = [0; MAX_HEADER];
                consumed = length.min(MAX_HEADER);
                if reader.read_exact(&mut bytes[..consumed]).is_err() {
                    break;
                }
                let (header, time) = packet_header(&bytes[..consumed]);
                if header < length {
                    stream.add(offset + header as u64, (length - header) as u64, time);
                }
            }
            reader.seek_relative((length - consumed) as i64)?;
            if reader.read_exact(&mut code).is_err() {
                break;
            }
        } else {
            // 次の印まで進める。
            code.rotate_left(1);
            if reader.read_exact(&mut code[3..]).is_err() {
                break;
            }
        }
        while code[..3] != [0, 0, 1] {
            code.rotate_left(1);
            if reader.read_exact(&mut code[3..]).is_err() {
                return Ok((video, audio));
            }
        }
    }
    Ok((video, audio))
}

fn is_mpeg2(stream: &mut Stream) -> io::Result<bool> {
    let mut start = Vec::new();
    stream.by_ref().take(HEADERS).read_to_end(&mut start)?;
    stream.position = 0;
    Ok(start.windows(4).any(|bytes| bytes == EXTENSION_START))
}

/// 復号を始めるところ。
#[derive(Default)]
struct Start {
    position: u64,
    /// 最初に出てくる画像の時刻。
    time: f64,
    broken: usize,
}

enum Decoding {
    One(Box<plmpeg::Decoder>),
    Two(Box<Mpeg2>),
}

struct Movie {
    stream: Stream,
    decoder: Decoding,
    /// `decoder` に渡し始めた位置の時刻。ミリ秒。
    origin: f64,
    /// 最初の画像の時刻。
    first_time: u64,
    /// 前の部分がないと復号できない、表示しない画像の数。
    broken: usize,
    is_finished: bool,
    /// 位置を変えてから、まだ読んでいない。
    is_restarted: bool,
    info: VideoInfo,
    audio: Option<Track>,
}

impl Movie {
    fn open(source: &SharedReader) -> Result<Self> {
        let (mut stream, audio) = find_streams(source).map_err(|error| error.to_string())?;
        let is_second = is_mpeg2(&mut stream).map_err(|error| error.to_string())?;
        let times: Vec<u64> = stream.parts.iter().filter_map(|part| part.time).collect();
        let first_time = times.first().copied().unwrap_or(0);
        let last_time = times.iter().max().copied().unwrap_or(0);
        let audio = (!audio.parts.is_empty())
            .then(|| Decoder::new(Box::new(audio)).ok())
            .flatten();
        let info = VideoInfo {
            width: 0,
            height: 0,
            frames_per_second: 0.0,
            milliseconds: 0,
        };
        let mut movie = Self {
            stream,
            decoder: if is_second {
                Decoding::Two(Box::new(Mpeg2::new()))
            } else {
                Decoding::One(Box::new(plmpeg::Decoder::new()))
            },
            origin: 0.0,
            first_time,
            broken: 0,
            is_finished: false,
            is_restarted: true,
            info,
            audio: audio.map(|decoder| Track::new(decoder, LoopInfo::default())),
        };
        movie.next().ok_or("MPEG の映像を復号できません")?;
        let ((width, height), rate) = movie.shape().ok_or("映像の大きさが分かりません")?;
        movie.info.width = width as i32;
        movie.info.height = height as i32;
        movie.info.frames_per_second = rate;
        movie.info.milliseconds =
            (last_time - first_time) * 1000 / CLOCK + (1000.0 / movie.info.frames_per_second) as u64;
        movie.restart(Start::default());
        Ok(movie)
    }

    /// 画像の大きさと、1 秒あたりの枚数。
    fn shape(&self) -> Option<((usize, usize), f64)> {
        match &self.decoder {
            Decoding::One(decoder) => {
                let sequence = decoder.sequence()?;
                Some(((sequence.width, sequence.height), sequence.frame_rate.as_f64()))
            }
            Decoding::Two(decoder) => Some((decoder.size()?, decoder.frame_rate())),
        }
    }

    fn restart(&mut self, start: Start) {
        self.broken = match &mut self.decoder {
            Decoding::One(decoder) => {
                decoder.reset();
                start.broken
            }
            Decoding::Two(decoder) => {
                decoder.reset();
                0
            }
        };
        self.stream.position = start.position;
        self.is_restarted = true;
        self.origin = start.time;
        self.is_finished = false;
    }

    /// 1 枚復号する。画像は `decoder` に残る。
    fn next(&mut self) -> Option<()> {
        let mut buffer = [0; 1 << 14];
        let decoder = match &mut self.decoder {
            Decoding::One(decoder) => decoder,
            Decoding::Two(decoder) => loop {
                match decoder.decode()? {
                    mpeg2::Status::Ready => return Some(()),
                    mpeg2::Status::Finished => return None,
                    mpeg2::Status::NeedsData => {
                        let is_start = std::mem::take(&mut self.is_restarted);
                        let position = self.stream.position;
                        let part = self.stream.part();
                        let part = part.filter(|part| is_start || part.start == position);
                        let time = part.and_then(|part| part.time);
                        match self.stream.read(&mut buffer).unwrap_or(0) {
                            0 => decoder.finish(),
                            count => decoder.push(&buffer[..count], time)?,
                        }
                    }
                }
            },
        };
        loop {
            match decoder.decode().ok()? {
                DecodeStatus::FrameReady => return Some(()),
                DecodeStatus::EndOfStream => return None,
                DecodeStatus::NeedMoreData if self.is_finished => return None,
                DecodeStatus::NeedMoreData => {
                    let count = self.stream.read(&mut buffer).unwrap_or(0);
                    if count == 0 {
                        self.is_finished = true;
                        decoder.finish();
                    } else {
                        decoder.push(&buffer[..count]).ok()?;
                    }
                }
            }
        }
    }

    /// `part` の中にある、復号を始められる位置。
    fn start_in(&mut self, part: Part) -> Option<Start> {
        let time = part.time?.saturating_sub(self.first_time) as f64 * 1000.0 / CLOCK as f64;
        self.stream.position = part.start;
        let mut bytes = Vec::new();
        self.stream
            .by_ref()
            .take(part.length + HEADERS)
            .read_to_end(&mut bytes)
            .ok()?;
        let index = bytes.windows(4).position(|bytes| bytes == SEQUENCE_START)?;
        let picture = index
            + bytes[index..]
                .windows(4)
                .position(|bytes| bytes == PICTURE_START)?;
        // 最初の画像より先に表示する画像は、前の部分を参照する。
        let broken = usize::from(bytes.get(picture + 4).copied()?) << 2
            | usize::from(bytes.get(picture + 5).copied()? >> 6);
        let time = time - broken as f64 * 1000.0 / self.info.frames_per_second;
        Some(Start {
            position: part.start + index as u64,
            time,
            broken,
        })
    }
}

fn picture(frame: &plmpeg::Frame) -> Bitmap {
    let planes = Planes {
        width: frame.width,
        height: frame.height,
        luma: (&frame.y.data, frame.y.width),
        blue: (&frame.cb.data, frame.cb.width),
        red: (&frame.cr.data, frame.cr.width),
    };
    yuv::to_bitmap(&planes, BT601)
}

impl VideoDecoder for Movie {
    fn info(&self) -> VideoInfo {
        self.info
    }

    fn read(&mut self) -> Option<(u64, Bitmap)> {
        for _ in 0..=std::mem::take(&mut self.broken) {
            self.next()?;
        }
        let (time, picture) = match &self.decoder {
            Decoding::One(decoder) => {
                let time = self.origin + decoder.last_frame_time() * 1000.0;
                (time, picture(decoder.frame()?))
            }
            Decoding::Two(decoder) => {
                let time = decoder.time()?.saturating_sub(self.first_time);
                (time as f64 * 1000.0 / CLOCK as f64, decoder.picture()?)
            }
        };
        Some((time.round() as u64, picture))
    }

    fn seek(&mut self, milliseconds: u64) {
        let time = self.first_time + milliseconds * CLOCK / 1000;
        let last = self
            .stream
            .parts
            .iter()
            .rposition(|part| part.time.is_some_and(|start| start <= time));
        for index in (1..=last.unwrap_or(0)).rev() {
            if let Some(start) = self.start_in(self.stream.parts[index]) {
                self.restart(start);
                return;
            }
        }
        self.restart(Start::default());
    }

    fn take_audio(&mut self) -> Option<Track> {
        self.audio.take()
    }
}

pub fn open(source: &SharedReader) -> Result<Box<dyn VideoDecoder>> {
    Ok(Box::new(Ahead::new(Movie::open(source)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_packet_headers() {
        // 90000 = 1 秒。
        let time = [0x21, 0x00, 0x05, 0xbf, 0x21];
        assert_eq!(time_of(&time), Some(90_000));
        let bytes = [&[0xff, 0xff, 0x40, 0x20][..], &time, &[0; 8]].concat();
        assert_eq!(packet_header(&bytes), (9, Some(90_000)));
        assert_eq!(packet_header(&[0x0f, 0, 0]), (1, None));
        assert_eq!(packet_header(&[0x80, 0, 2, 0, 0]), (5, None));
    }
}
