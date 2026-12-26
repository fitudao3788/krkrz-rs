//! OS の機能を使わない、WMV と WMA の復号。

use std::{
    collections::VecDeque,
    io::{Read, Seek, SeekFrom},
};

use krkrz_audio::{AudioSource, LoopInfo, Track};
use krkrz_core::platform::{VideoDecoder, VideoInfo};
use krkrz_graphics::Bitmap;
use wmv_decoder::{
    AsfWmaDecoder, DecoderError, Wmv2Decoder, Wmv3Decoder, Wvc1Decoder, YuvFrame,
    asf::{AsfFile, AsfPayload},
};

use crate::buffered::Buffered;
use crate::{
    ahead::Ahead,
    shared::SharedReader,
    yuv::{self, BT601, Planes},
};

type Result<T> = std::result::Result<T, DecoderError>;

/// ファイルの先頭にある、大きさの欄まで含めた見出しの長さ。
const HEADER_START: usize = 24;
/// Extended Stream Properties Object の目印。
const STREAM_DETAILS: [u8; 16] = [
    0xcb, 0xa5, 0xe6, 0x14, 0x72, 0xc6, 0x32, 0x43, 0x83, 0x99, 0xa9, 0x69, 0x52, 0x06, 0x5b, 0x5a,
];
/// その中での、ストリームの番号と 1 コマの長さの位置。
const DETAILS_STREAM: usize = 72;
const DETAILS_FRAME_TIME: usize = 76;
const DEFAULT_FRAMES_PER_SECOND: f64 = 30.0;
/// 音声は前の部分と重ねて復号するので、これだけ前から読む。ミリ秒。
const AUDIO_LEAD: u64 = 300;
/// 先頭の近くは時刻が不規則なので、これより前へは最初から復号して移る。ミリ秒。
const FROM_START: u64 = 2000;
const WMA_PROFESSIONAL: u16 = 0x162;
/// 音声の壊れたデータが続いたときに、諦める回数。
const MAX_BROKEN: usize = 100;

/// 1 つのストリームのデータを順に読む。
struct Packets {
    source: SharedReader,
    file: AsfFile,
    stream: u8,
    /// 次に読むパケット。
    next: u64,
    ready: VecDeque<AsfPayload>,
}

impl Packets {
    fn new(source: &SharedReader, stream: u8) -> Result<Self> {
        let mut source = source.clone();
        source.seek(SeekFrom::Start(0))?;
        let file = AsfFile::open(&mut source)?;
        Ok(Self {
            source,
            file,
            stream,
            next: 0,
            ready: VecDeque::new(),
        })
    }

    /// パケット `index` から読み直す。
    fn restart(&mut self, index: u64) -> Result<()> {
        self.ready.clear();
        self.next = index;
        // 組み立て途中のデータを捨てる。
        self.source.seek(SeekFrom::Start(0))?;
        self.file = AsfFile::open(&mut self.source)?;
        self.source.seek(SeekFrom::Start(
            self.file.data_offset + index * u64::from(self.file.packet_size),
        ))?;
        Ok(())
    }

    /// 次のデータ。終わりか、続けられない誤りなら `None`。
    fn next(&mut self) -> Option<AsfPayload> {
        while self.ready.is_empty() {
            if self.next >= self.file.packet_count {
                return None;
            }
            self.next += 1;
            let payloads = self.file.read_packet(&mut self.source).ok()?;
            self.ready.extend(
                payloads
                    .into_iter()
                    .filter(|payload| payload.stream_number == self.stream),
            );
        }
        self.ready.pop_front()
    }

    /// 最初のデータが `milliseconds` 以前の、最後のパケット。
    fn find(&mut self, milliseconds: u64) -> Result<u64> {
        let (mut first, mut last) = (0, self.file.packet_count);
        while last - first > 1 {
            let middle = (first + last) / 2;
            self.restart(middle)?;
            if self
                .next()
                .is_some_and(|payload| u64::from(payload.pts_ms) <= milliseconds)
            {
                first = middle;
            } else {
                last = middle;
            }
        }
        Ok(first)
    }

    /// `milliseconds` 以前で最後の、単独で復号できるデータの手前に移る。
    fn seek(&mut self, milliseconds: u64) -> Result<()> {
        let first = self.find(milliseconds)?;
        let mut distance = 16;
        loop {
            let start = first.saturating_sub(distance);
            self.restart(start)?;
            let mut found = None;
            while let Some(payload) = self
                .next()
                .filter(|payload| u64::from(payload.pts_ms) <= milliseconds)
            {
                if payload.is_key_frame {
                    found = Some(payload.pts_ms);
                }
            }
            self.restart(start)?;
            if let Some(time) = found {
                while let Some(payload) = self.next() {
                    if payload.is_key_frame && payload.pts_ms == time {
                        self.ready.push_front(payload);
                        break;
                    }
                }
                return Ok(());
            }
            if start == 0 {
                return Ok(());
            }
            distance *= 4;
        }
    }
}

enum Pictures {
    Wmv2(Box<Wmv2Decoder>),
    Wmv3(Box<Wmv3Decoder>),
    Wvc1(Box<Wvc1Decoder>),
}

impl Pictures {
    fn decode(&mut self, payload: &AsfPayload) -> Result<Option<YuvFrame>> {
        let (data, is_key, time) = (&payload.data, payload.is_key_frame, payload.pts_ms);
        match self {
            Self::Wmv2(decoder) => decoder.decode_frame_owned(data, is_key),
            Self::Wmv3(decoder) => decoder.decode_frame_owned(data, is_key, time),
            Self::Wvc1(decoder) => decoder.decode_frame_owned(data, is_key, time),
        }
    }
}

struct Movie {
    packets: Packets,
    pictures: Pictures,
    info: VideoInfo,
    audio: Option<Track>,
}

impl Movie {
    fn open(source: &SharedReader) -> Result<Self> {
        let mut packets = Packets::new(source, 0)?;
        let file = &packets.file;
        let unsupported = || DecoderError::Unsupported("対応している映像がありません".into());
        let stream = file.video_streams.first().ok_or_else(unsupported)?;
        let (width, height, extra) = (stream.width, stream.height, &stream.extra_data);
        let pictures = match stream.codec_four_cc.to_ascii_uppercase().as_slice() {
            b"WMV1" | b"WMV2" => Pictures::Wmv2(Wmv2Decoder::new(width, height, extra).into()),
            b"WMV3" => Pictures::Wmv3(Wmv3Decoder::new(width, height, extra)?.into()),
            b"WVC1" => Pictures::Wvc1(Wvc1Decoder::new(width, height, extra)?.into()),
            _ => return Err(unsupported()),
        };
        let number = stream.stream_number;
        let info = VideoInfo {
            width: width as i32,
            height: height as i32,
            frames_per_second: frames_per_second(source, number)?.unwrap_or(DEFAULT_FRAMES_PER_SECOND),
            milliseconds: file.play_duration_ms.unwrap_or(0),
        };
        packets.stream = number;
        packets.restart(0)?;
        let audio = Sound::open(source)
            .ok()
            .map(|sound| Track::new(sound, LoopInfo::default()));
        Ok(Self {
            packets,
            pictures,
            info,
            audio,
        })
    }
}

/// ヘッダーに書かれた、1 秒あたりのコマ数。
fn frames_per_second(source: &SharedReader, stream: u8) -> Result<Option<f64>> {
    let mut source = source.clone();
    source.seek(SeekFrom::Start(0))?;
    let mut header = vec![0; HEADER_START];
    source.read_exact(&mut header)?;
    let size = u64::from_le_bytes(*header.last_chunk().unwrap_or(&[0; 8]));
    source
        .take(size.saturating_sub(HEADER_START as u64))
        .read_to_end(&mut header)?;
    let details = header
        .windows(STREAM_DETAILS.len())
        .enumerate()
        .filter(|(_, bytes)| *bytes == STREAM_DETAILS);
    for (start, _) in details {
        let details = &header[start..];
        if details.get(DETAILS_STREAM) == Some(&stream)
            && let Some(time) = details
                .get(DETAILS_FRAME_TIME..)
                .and_then(|rest| rest.first_chunk())
        {
            let time = u64::from_le_bytes(*time);
            return Ok((time > 0).then(|| 1e7 / time as f64));
        }
    }
    Ok(None)
}

/// OS の復号に合わせて、BT.601 で変換する。
fn picture(frame: &YuvFrame) -> Bitmap {
    let width = frame.width as usize;
    let planes = Planes {
        width,
        height: frame.height as usize,
        luma: (&frame.y, width),
        blue: (&frame.cb, width / 2),
        red: (&frame.cr, width / 2),
    };
    yuv::to_bitmap(&planes, BT601)
}

impl VideoDecoder for Movie {
    fn info(&self) -> VideoInfo {
        self.info
    }

    fn read(&mut self) -> Option<(u64, Bitmap)> {
        loop {
            let payload = self.packets.next()?;
            // 壊れた 1 コマだけなら、飛ばして続ける。
            if let Ok(Some(frame)) = self.pictures.decode(&payload) {
                return Some((u64::from(payload.pts_ms), picture(&frame)));
            }
        }
    }

    fn seek(&mut self, milliseconds: u64) {
        let _ = self.packets.seek(milliseconds);
    }

    fn take_audio(&mut self) -> Option<Track> {
        self.audio.take()
    }
}

/// 途中のパケットから始まるファイルに見せる。
struct Shortened {
    source: SharedReader,
    /// ヘッダーが終わり、パケットが始まる位置。
    data: u64,
    /// 飛ばすパケットの長さ。
    skipped: u64,
    /// パケットが終わる位置。
    end: u64,
}

impl Shortened {
    fn new(packets: &Packets, first: u64) -> Self {
        let (data, size) = (packets.file.data_offset, u64::from(packets.file.packet_size));
        let mut source = packets.source.clone();
        // 失敗しても、読み取りの誤りとして分かる。
        let _ = source.seek(SeekFrom::Start(0));
        Self {
            source,
            data,
            skipped: first * size,
            end: data + packets.file.packet_count * size,
        }
    }
}

impl Read for Shortened {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        let position = self.source.stream_position()?;
        let end = if position < self.data { self.data } else { self.end };
        let count = output.len().min(end.saturating_sub(position) as usize);
        let count = self.source.read(&mut output[..count])?;
        if position < self.data && position + count as u64 == self.data {
            self.source.seek(SeekFrom::Start(self.data + self.skipped))?;
        }
        Ok(count)
    }
}

impl Seek for Shortened {
    fn seek(&mut self, target: SeekFrom) -> std::io::Result<u64> {
        let shift = |position: u64| {
            if position >= self.data {
                position + self.skipped
            } else {
                position
            }
        };
        let position = self.source.stream_position()?;
        let own = if position >= self.data {
            position - self.skipped
        } else {
            position
        };
        let target = match target {
            SeekFrom::Start(position) => position,
            SeekFrom::Current(distance) => own
                .checked_add_signed(distance)
                .ok_or(std::io::ErrorKind::InvalidInput)?,
            SeekFrom::End(_) => return Err(std::io::ErrorKind::Unsupported.into()),
        };
        self.source.seek(SeekFrom::Start(shift(target)))?;
        Ok(target)
    }
}

/// 次に復号する音声の位置。フレーム。
enum Place {
    At(i64),
    Unknown,
    /// 次のデータは、前が欠けていて使えない。
    Broken,
}

struct Sound {
    packets: Packets,
    decoder: AsfWmaDecoder<Shortened>,
    rate: u32,
    channels: usize,
    total: u64,
    samples: Vec<f32>,
    /// `samples` の読んだ位置。
    used: usize,
    /// 位置を変えたあと、この位置より前は捨てる。
    wanted: u64,
    /// 先頭に付く、余分な音声の長さ。
    lead: i64,
    /// 時刻が示す位置と、本来の位置の差。
    delay: i64,
    /// 一度に復号される長さ。
    unit: u32,
    place: Place,
}

impl Sound {
    fn open(source: &SharedReader) -> Result<Self> {
        let mut packets = Packets::new(source, 0)?;
        let decoder = AsfWmaDecoder::open(Shortened::new(&packets, 0))?;
        let (rate, channels) = (decoder.sample_rate(), usize::from(decoder.channels().max(1)));
        let total = decoder.duration_ms().unwrap_or(0) * u64::from(rate) / 1000;
        let info = packets
            .file
            .audio_streams
            .first()
            .ok_or_else(|| DecoderError::Unsupported("音声がありません".into()))?;
        packets.stream = info.stream_number;
        let unit = match rate {
            0..=16000 => 512,
            16001..=22050 => 1024,
            _ => 2048,
        };
        // OS の復号と比べて求めた値。
        let (lead, delay) = if info.format_tag == WMA_PROFESSIONAL {
            (0, 2)
        } else {
            (2, 1)
        };
        let (lead, delay) = (lead * i64::from(unit), delay * i64::from(unit));
        let place = Place::At(-lead);
        Ok(Self {
            packets,
            decoder,
            rate,
            channels,
            total,
            samples: Vec::new(),
            used: 0,
            wanted: 0,
            lead,
            delay,
            unit,
            place,
        })
    }

    /// 時刻が `milliseconds` のデータから復号した音声の、本来の位置。
    ///
    /// 時刻はミリ秒に丸められているが、音声はいつもひとまとまりの倍数の位置から始まる。
    fn position_of(&self, milliseconds: u32) -> i64 {
        let unit = self.unit as i64;
        let position = i64::from(milliseconds) * i64::from(self.rate) / 1000;
        (position + unit / 2).div_euclid(unit) * unit - self.delay
    }
}

impl Buffered for Sound {
    fn channel_count(&self) -> usize {
        self.channels
    }

    fn buffer(&mut self) -> (&[f32], &mut usize) {
        (&self.samples, &mut self.used)
    }

    fn fill(&mut self) -> bool {
        self.used = 0;
        self.samples.clear();
        for _ in 0..MAX_BROKEN {
            let frame = match self.decoder.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => return false,
                Err(_) => {
                    self.place = Place::Broken;
                    continue;
                }
            };
            let start = match self.place {
                // 前のデータの続きから始まるので、欠けている。
                Place::Broken => {
                    self.place = Place::Unknown;
                    continue;
                }
                Place::Unknown => self.position_of(frame.pts_ms),
                Place::At(position) => position,
            };
            self.samples = frame.frame.samples;
            self.place = Place::At(start + (self.samples.len() / self.channels) as i64);
            let skipped = (self.wanted as i64 - start).max(0) as usize;
            self.used = (skipped * self.channels).min(self.samples.len());
            return true;
        }
        false
    }
}

impl AudioSource for Sound {
    fn rate(&self) -> u32 {
        self.rate
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn total(&self) -> u64 {
        self.total
    }

    fn seek(&mut self, position: u64) {
        self.samples.clear();
        self.used = 0;
        self.wanted = position;
        let milliseconds = position * 1000 / u64::from(self.rate);
        let first = if milliseconds < FROM_START {
            Ok(0)
        } else {
            self.packets.find(milliseconds - AUDIO_LEAD)
        };
        let Ok(first) = first else { return };
        if let Ok(decoder) = AsfWmaDecoder::open(Shortened::new(&self.packets, first)) {
            self.decoder = decoder;
            self.place = if first == 0 {
                Place::At(-self.lead)
            } else {
                Place::Broken
            };
        }
    }

    fn read(&mut self, output: &mut Vec<f32>, frames: usize) -> usize {
        self.read_buffered(output, frames)
    }
}

pub fn open(source: SharedReader) -> Result<Box<dyn VideoDecoder>> {
    Ok(Box::new(Ahead::new(Movie::open(&source)?)))
}
