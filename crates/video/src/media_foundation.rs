//! Windows の Media Foundation による復号。

use std::cell::Cell;

use std::sync::Once;

use krkrz_audio::{AudioSource, LoopInfo, Track};
use krkrz_core::platform::{VideoDecoder, VideoInfo};
use krkrz_graphics::Bitmap;
use windows::Win32::{
    Foundation::E_UNEXPECTED,
    Media::MediaFoundation::{
        IMFAttributes, IMFMediaType, IMFSample, IMFSourceReader, MF_API_VERSION, MF_BYTESTREAM_CONTENT_TYPE,
        MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
        MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE,
        MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION, MF_SOURCE_READER_ALL_STREAMS,
        MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_ENDOFSTREAM,
        MFAudioFormat_Float, MFCreateAttributes, MFCreateMFByteStreamOnStream, MFCreateMediaType,
        MFCreateSourceReaderFromByteStream, MFMediaType_Audio, MFMediaType_Video, MFSTARTUP_LITE, MFStartup,
        MFVideoFormat_RGB32,
    },
    System::Com::{
        COINIT_MULTITHREADED, CoInitializeEx,
        StructuredStorage::{PROPVARIANT, PropVariantToInt64},
    },
};
use windows_core::{GUID, Interface, Result};

use crate::buffered::Buffered;
use crate::{shared::SharedReader, stream::Stream};

/// Media Foundation の時刻の単位 (100 ナノ秒) で表した 1 ミリ秒と 1 秒。
const MILLISECOND: i64 = 10_000;
const SECOND: i64 = 1000 * MILLISECOND;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

fn start_up() -> Result<()> {
    static STARTED: Once = Once::new();
    // SAFETY: 引数に前提条件はない。すでに別の方式で始まっていれば、その方式のまま使える。
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut result = Ok(());
    // SAFETY: 引数に前提条件はない。
    STARTED.call_once(|| result = unsafe { MFStartup(MF_API_VERSION, MFSTARTUP_LITE) });
    result
}

/// 映像か音声の片方だけを読む。
struct Reader {
    reader: IMFSourceReader,
    stream: u32,
    /// 最初のデータの時刻。0 から始まらないファイルがある。
    origin: Cell<i64>,
    is_at_start: Cell<bool>,
}

// SAFETY: Media Foundation のオブジェクトは、どのスレッドからでも使える。同時に使われるのは 1 つのスレッドだけ。
unsafe impl Send for Reader {}

impl Reader {
    fn open(source: &SharedReader, stream: u32, major: &GUID, format: &GUID) -> Result<Self> {
        start_up()?;
        // SAFETY: どれも有効なオブジェクトと、呼び出しの間だけ使われる参照を渡している。
        unsafe {
            let bytes = MFCreateMFByteStreamOnStream(&Stream::create(source))?;
            if let Ok(attributes) = bytes.cast::<IMFAttributes>() {
                attributes.SetString(&MF_BYTESTREAM_CONTENT_TYPE, windows_core::w!("video/x-ms-wmv"))?;
            }
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes = attributes.ok_or(E_UNEXPECTED)?;
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let reader = MFCreateSourceReaderFromByteStream(&bytes, &attributes)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(stream, true)?;
            let wanted = MFCreateMediaType()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, format)?;
            if stream == AUDIO {
                copy_audio_shape(&reader.GetNativeMediaType(stream, 0)?, &wanted)?;
            }
            reader.SetCurrentMediaType(stream, None, &wanted)?;
            Ok(Self {
                reader,
                stream,
                origin: Cell::new(0),
                is_at_start: Cell::new(true),
            })
        }
    }

    fn media_type(&self) -> Result<IMFMediaType> {
        // SAFETY: 引数に前提条件はない。
        unsafe { self.reader.GetCurrentMediaType(self.stream) }
    }

    fn duration(&self) -> Result<i64> {
        // SAFETY: 引数に前提条件はなく、受け取った値は `PROPVARIANT` が解放する。
        unsafe {
            let value = self
                .reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?;
            PropVariantToInt64(&value)
        }
    }

    fn seek(&self, time: i64) {
        if time != 0 && self.is_at_start.get() {
            // 時刻の基準を調べる。
            self.next();
        }
        self.is_at_start.set(time == 0);
        let time = if time == 0 { 0 } else { time + self.origin.get() };
        // SAFETY: 引数はどちらも、呼び出しの間だけ使われる。
        let _ = unsafe {
            self.reader
                .SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(time))
        };
    }

    /// 次のデータと、その時刻。終わりか、続けられない誤りなら `None`。
    fn next(&self) -> Option<(i64, IMFSample)> {
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            // SAFETY: 結果を受け取る場所は、どれも有効。
            unsafe {
                self.reader.ReadSample(
                    self.stream,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                )
            }
            .ok()?;
            if let Some(sample) = sample {
                if self.is_at_start.take() {
                    self.origin.set(time.max(0));
                }
                return Some((time - self.origin.get(), sample));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return None;
            }
        }
    }
}

/// 周波数とチャンネル数を元の音声に合わせる。指定しないと、低い品質が選ばれることがある。
fn copy_audio_shape(original: &IMFMediaType, wanted: &IMFMediaType) -> Result<()> {
    const SAMPLE_BYTES: u32 = 4;
    // SAFETY: 引数に前提条件はない。
    unsafe {
        let rate = original.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
        let channels = original.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?;
        wanted.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        wanted.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
        wanted.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, SAMPLE_BYTES * 8)?;
        wanted.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, SAMPLE_BYTES * channels)?;
        wanted.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, SAMPLE_BYTES * channels * rate)
    }
}

/// `sample` の中身を渡す。
fn with_bytes<T>(sample: &IMFSample, operation: impl FnOnce(&[u8]) -> T) -> Result<T> {
    // SAFETY: `Lock` から `Unlock` までの間は、`length` バイトを読める。
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut start, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut start, None, Some(&mut length))?;
        let result = operation(std::slice::from_raw_parts(start, length as usize));
        buffer.Unlock()?;
        Ok(result)
    }
}

struct Movie {
    video: Reader,
    info: VideoInfo,
    /// 1 行のバイト数。負なら、下の行から並んでいる。
    stride: i32,
    audio: Option<Track>,
}

fn picture(bytes: &[u8], info: &VideoInfo, stride: i32) -> Bitmap {
    let (width, height) = (info.width as usize, info.height as usize);
    let row_bytes = stride.unsigned_abs() as usize;
    let mut pixels = Vec::with_capacity(width * height);
    for row in 0..height {
        let row = if stride < 0 { height - 1 - row } else { row };
        let row = bytes.get(row * row_bytes..).unwrap_or_default();
        let line = row
            .as_chunks::<4>()
            .0
            .iter()
            .take(width)
            .map(|pixel| u32::from_le_bytes([pixel[0], pixel[1], pixel[2], 0xff]));
        pixels.extend(line);
    }
    pixels.resize(width * height, 0xff00_0000);
    Bitmap::from_pixels(info.width, info.height, pixels)
}

impl VideoDecoder for Movie {
    fn info(&self) -> VideoInfo {
        self.info
    }

    fn read(&mut self) -> Option<(u64, Bitmap)> {
        let (time, sample) = self.video.next()?;
        let image = with_bytes(&sample, |bytes| picture(bytes, &self.info, self.stride)).ok()?;
        Some(((time / MILLISECOND).max(0) as u64, image))
    }

    fn seek(&mut self, milliseconds: u64) {
        self.video.seek(milliseconds as i64 * MILLISECOND);
    }

    fn take_audio(&mut self) -> Option<Track> {
        self.audio.take()
    }
}

struct Sound {
    reader: Reader,
    rate: u32,
    channels: usize,
    total: u64,
    samples: Vec<f32>,
    /// `samples` の読んだ位置。
    used: usize,
    /// 位置を変えたあと、この位置より前は捨てる。
    wanted: u64,
}

impl Sound {
    fn open(source: &SharedReader) -> Result<Self> {
        let reader = Reader::open(source, AUDIO, &MFMediaType_Audio, &MFAudioFormat_Float)?;
        let kind = reader.media_type()?;
        // SAFETY: 引数に前提条件はない。
        let (rate, channels) = unsafe {
            (
                kind.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?,
                kind.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?,
            )
        };
        let total = (reader.duration()? as i128 * i128::from(rate) / i128::from(SECOND)) as u64;
        Ok(Self {
            reader,
            rate,
            channels: channels.max(1) as usize,
            total,
            samples: Vec::new(),
            used: 0,
            wanted: 0,
        })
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
        let Some((time, sample)) = self.reader.next() else {
            return false;
        };
        let samples = &mut self.samples;
        let convert = |bytes: &[u8]| {
            samples.extend(
                bytes
                    .as_chunks()
                    .0
                    .iter()
                    .map(|sample| f32::from_le_bytes(*sample)),
            );
        };
        if with_bytes(&sample, convert).is_err() {
            return false;
        }
        let start = (time as i128 * i128::from(self.rate) / i128::from(SECOND)) as u64;
        let skipped = self.wanted.saturating_sub(start) as usize * self.channels;
        self.used = skipped.min(self.samples.len());
        true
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
        self.reader
            .seek((i128::from(position) * i128::from(SECOND) / i128::from(self.rate)) as i64);
    }

    fn read(&mut self, output: &mut Vec<f32>, frames: usize) -> usize {
        self.read_buffered(output, frames)
    }
}

pub fn open(source: SharedReader) -> Result<Box<dyn VideoDecoder>> {
    let video = Reader::open(&source, VIDEO, &MFMediaType_Video, &MFVideoFormat_RGB32)?;
    let kind = video.media_type()?;
    // SAFETY: 引数に前提条件はない。
    let (frame_size, frame_rate, stride) = unsafe {
        (
            kind.GetUINT64(&MF_MT_FRAME_SIZE)?,
            kind.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(30 << 32 | 1),
            kind.GetUINT32(&MF_MT_DEFAULT_STRIDE),
        )
    };
    let halves = |value: u64| ((value >> 32) as u32, value as u32);
    let ((width, height), (count, per)) = (halves(frame_size), halves(frame_rate));
    let info = VideoInfo {
        width: width as i32,
        height: height as i32,
        frames_per_second: f64::from(count) / f64::from(per.max(1)),
        milliseconds: (video.duration()? / MILLISECOND) as u64,
    };
    let stride = stride.map_or(width as i32 * 4, |stride| stride as i32);
    let audio = Sound::open(&source)
        .ok()
        .map(|sound| Track::new(sound, LoopInfo::default()));
    Ok(Box::new(Movie {
        video,
        info,
        stride,
        audio,
    }))
}
