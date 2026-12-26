//! OS の機能を使わない、MP4 の中の H.264 の復号。

use std::{cmp::Reverse, collections::BinaryHeap};

use krkrz_audio::{Decoder, LoopInfo, Track, media_stream};
use krkrz_core::platform::{VideoDecoder, VideoInfo};
use krkrz_graphics::Bitmap;
use rust_h264::{
    decoder::Frame,
    nal::{NalUnitType, parse_avcc, parse_avcc_config},
    threading::ThreadedDecoder,
};
use symphonia::core::{
    codecs::video::well_known::CODEC_ID_H264,
    formats::{FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    units::{TimeBase, Timestamp},
};

use crate::{
    ahead::Ahead,
    shared::SharedReader,
    yuv::{self, BT601, BT709, Planes},
};

type Result<T> = std::result::Result<T, String>;

const DEFAULT_FRAMES_PER_SECOND: f64 = 30.0;
/// これより縦に大きければ、高い解像度の動画とみなす。
const STANDARD_HEIGHT: u32 = 576;
/// 同時に復号する画像の数。
const THREADS: usize = 4;
/// 単独で復号できる画像を探すときに、最初に戻る長さ。ミリ秒。
const FIRST_STEP: u64 = 500;

fn open_format(source: &SharedReader) -> Result<Box<dyn FormatReader>> {
    symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            media_stream(Box::new(source.clone()))?,
            Default::default(),
            Default::default(),
        )
        .map_err(|error| error.to_string())
}

struct Movie {
    source: SharedReader,
    format: Box<dyn FormatReader>,
    track: u32,
    time_base: TimeBase,
    /// `avcC` の中身。
    configuration: Box<[u8]>,
    length_size: usize,
    decoder: ThreadedDecoder,
    /// 最初に表示する画像の時刻。並べ替えの分だけ、0 からずれている。
    first_time: i64,
    /// 復号中の画像の時刻。表示する順に取り出す。
    times: BinaryHeap<Reverse<i64>>,
    ready: std::collections::VecDeque<Frame>,
    has_ended: bool,
    info: VideoInfo,
    audio: Option<Track>,
}

impl Movie {
    fn open(source: &SharedReader) -> Result<Self> {
        let format = open_format(source)?;
        let track = format
            .default_track(TrackType::Video)
            .ok_or("映像が含まれていません")?;
        let parameters = track
            .codec_params
            .as_ref()
            .and_then(|parameters| parameters.video())
            .ok_or("映像の形式が不明です")?;
        if parameters.codec != CODEC_ID_H264 {
            return Err("H.264 以外の映像には対応していません".into());
        }
        let configuration = parameters
            .extra_data
            .first()
            .ok_or("映像の情報がありません")?
            .data
            .clone();
        let length_size = parse_avcc_config(&configuration)?.length_size;
        let time_base = track.time_base.ok_or("映像の時刻の単位が不明です")?;
        let track_id = track.id;
        let frames = track.num_frames;
        let duration = track.duration.map_or(0, |duration| duration.get());
        let milliseconds = (seconds(time_base, duration as i64) * 1000.0).round() as u64;
        let (width, height) = (parameters.width.unwrap_or(0), parameters.height.unwrap_or(0));
        let audio = Decoder::new(Box::new(source.clone()))
            .ok()
            .map(|decoder| Track::new(decoder, LoopInfo::default()));
        let mut movie = Self {
            source: source.clone(),
            format,
            track: track_id,
            time_base,
            configuration,
            length_size,
            decoder: ThreadedDecoder::new(THREADS),
            first_time: 0,
            times: BinaryHeap::new(),
            ready: Default::default(),
            has_ended: false,
            info: VideoInfo {
                width: width.into(),
                height: height.into(),
                frames_per_second: DEFAULT_FRAMES_PER_SECOND,
                milliseconds,
            },
            audio,
        };
        movie.measure(frames)?;
        Ok(movie)
    }

    /// 最初の画像から大きさとコマ数を調べ、先頭に戻す。
    fn measure(&mut self, frames: Option<u64>) -> Result<()> {
        self.restart(0)?;
        self.fill();
        if let Some(frame) = self.ready.front() {
            (self.info.width, self.info.height) = (frame.width as i32, frame.height as i32);
        }
        let mut times: Vec<_> = Vec::new();
        self.restart(0)?;
        while times.len() < 30
            && let Some((time, _)) = self.next_packet()
        {
            times.push(time);
        }
        times.sort();
        self.first_time = times.first().copied().unwrap_or(0);
        if let (Some(first), Some(last)) = (times.first(), times.last())
            && last > first
        {
            self.info.frames_per_second = (times.len() - 1) as f64 / seconds(self.time_base, last - first);
        }
        if self.info.milliseconds == 0 {
            self.info.milliseconds =
                (frames.unwrap_or(0) as f64 * 1000.0 / self.info.frames_per_second) as u64;
        }
        self.restart(0)
    }

    fn next_packet(&mut self) -> Option<(i64, Box<[u8]>)> {
        while let Ok(Some(packet)) = self.format.next_packet() {
            if packet.track_id == self.track {
                return Some((packet.pts.get(), packet.data));
            }
        }
        None
    }

    fn milliseconds(&self, time: i64) -> u64 {
        (seconds(self.time_base, time - self.first_time).max(0.0) * 1000.0).round() as u64
    }

    fn time_at(&self, milliseconds: u64) -> i64 {
        (milliseconds as f64 / 1000.0 / seconds(self.time_base, 1)) as i64 + self.first_time
    }

    /// `time` の画像から読み直す。
    fn restart(&mut self, time: i64) -> Result<()> {
        let ts = Timestamp::new(time);
        // 終わりまで読んだあとは、位置を変えても続きを読めないので、開き直す。
        self.format = open_format(&self.source)?;
        self.format
            .seek(
                SeekMode::Coarse,
                SeekTo::Timestamp {
                    ts,
                    track_id: self.track,
                },
            )
            .map_err(|error| error.to_string())?;
        self.decoder = ThreadedDecoder::new(THREADS);
        self.times.clear();
        self.ready.clear();
        self.has_ended = false;
        let configuration = parse_avcc_config(&self.configuration)?;
        for nal in configuration.sps_nals.iter().chain(&configuration.pps_nals) {
            self.decoder
                .decode_nal(nal)
                .map_err(|error| format!("{error:?}"))?;
        }
        Ok(())
    }

    /// `start` から `end` までで最後の、単独で復号できる画像の時刻。
    fn find_key(&mut self, start: u64, end: u64) -> Option<i64> {
        self.restart(self.time_at(start)).ok()?;
        let mut found = None;
        while let Some((time, data)) = self.next_packet() {
            if self.milliseconds(time) > end {
                break;
            }
            if parse_avcc(&data, self.length_size)
                .iter()
                .any(|nal| nal.nal_unit_type == NalUnitType::SliceIdr)
            {
                found = Some(time);
            }
        }
        found
    }

    fn fill(&mut self) {
        while self.ready.is_empty() && !self.has_ended {
            let Some((time, data)) = self.next_packet() else {
                self.has_ended = true;
                self.ready.extend(self.decoder.flush());
                return;
            };
            self.times.push(Reverse(time));
            for nal in parse_avcc(&data, self.length_size) {
                // 壊れた部分だけなら、飛ばして続ける。
                self.ready
                    .extend(self.decoder.decode_nal(&nal).unwrap_or_default());
            }
        }
    }
}

fn seconds(base: TimeBase, time: i64) -> f64 {
    time as f64 * f64::from(base.numer.get()) / f64::from(base.denom.get())
}

fn picture(frame: &Frame) -> Option<Bitmap> {
    if frame.bit_depth != 8 || frame.chroma_height() != frame.height.div_ceil(2) {
        return None;
    }
    let chroma_width = frame.chroma_width() as usize;
    let planes = Planes {
        width: frame.width as usize,
        height: frame.height as usize,
        luma: (&frame.y, frame.width as usize),
        blue: (&frame.u, chroma_width),
        red: (&frame.v, chroma_width),
    };
    Some(yuv::to_bitmap(
        &planes,
        if frame.height > STANDARD_HEIGHT {
            BT709
        } else {
            BT601
        },
    ))
}

impl VideoDecoder for Movie {
    fn info(&self) -> VideoInfo {
        self.info
    }

    fn read(&mut self) -> Option<(u64, Bitmap)> {
        loop {
            self.fill();
            let frame = self.ready.pop_front()?;
            let Reverse(time) = self.times.pop()?;
            if let Some(image) = picture(&frame) {
                return Some((self.milliseconds(time), image));
            }
        }
    }

    fn seek(&mut self, milliseconds: u64) {
        let mut step = FIRST_STEP;
        let mut key = 0;
        while step < milliseconds + FIRST_STEP {
            let start = milliseconds.saturating_sub(step);
            if let Some(time) = self.find_key(start, milliseconds) {
                key = time;
                break;
            }
            step *= 4;
        }
        let _ = self.restart(key);
    }

    fn take_audio(&mut self) -> Option<Track> {
        self.audio.take()
    }
}

pub fn open(source: &SharedReader) -> Result<Box<dyn VideoDecoder>> {
    Ok(Box::new(Ahead::new(Movie::open(source)?)))
}
