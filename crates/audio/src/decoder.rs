//! 圧縮された音声を、ファイルを順に読みながら復号する。

use std::{
    io::{self, Read, Seek, SeekFrom},
    sync::{Mutex, PoisonError},
};

use symphonia::core::{
    codecs::audio::{
        AudioDecoder, AudioDecoderOptions,
        well_known::{CODEC_ID_ADPCM_IMA_WAV, CODEC_ID_ADPCM_MS, CODEC_ID_OPUS, CODEC_ID_VORBIS},
    },
    errors::Error,
    formats::{FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::{MediaSource, MediaSourceStream},
    units::Timestamp,
};

use crate::{
    Result,
    opus::{self, OpusCodec},
};

pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

struct Source {
    reader: Mutex<Box<dyn ReadSeek>>,
    size: u64,
}

impl Read for Source {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.reader
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .read(buffer)
    }
}

impl Seek for Source {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.reader
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .seek(position)
    }
}

impl MediaSource for Source {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.size)
    }
}

/// 音声や動画の入れ物を読むためのもの。
pub fn media_stream(mut reader: Box<dyn ReadSeek>) -> Result<MediaSourceStream<'static>> {
    let size = reader
        .seek(SeekFrom::End(0))
        .and_then(|size| reader.rewind().map(|()| size))
        .map_err(|error| error.to_string())?;
    Ok(MediaSourceStream::new(
        Box::new(Source {
            reader: Mutex::new(reader),
            size,
        }),
        Default::default(),
    ))
}

/// 音声の供給元。
pub trait AudioSource: Send {
    fn rate(&self) -> u32;
    fn channels(&self) -> usize;
    fn total(&self) -> u64;
    fn seek(&mut self, position: u64);
    /// `frames` フレームを `output` に加える。終わりに達すると少なくなる。
    fn read(&mut self, output: &mut Vec<f32>, frames: usize) -> usize;
}

enum Codec {
    Symphonia(Box<dyn AudioDecoder>),
    Opus(Box<OpusCodec>),
}

/// 必要な分だけ読みながら復号する。位置と長さはフレーム単位。
pub struct Decoder {
    format: Box<dyn FormatReader>,
    codec: Codec,
    track: u32,
    rate: u32,
    channels: usize,
    total: u64,
    /// 復号したパケット。
    packet: Vec<f32>,
    /// `packet` の読んだ位置。サンプル単位。
    used: usize,
    /// この位置より前は捨てる。
    wanted: u64,
    /// 復号器が安定するまでの、聞かせない長さ。
    delay: u64,
    /// 途中へ直接移れない形式。
    is_sequential: bool,
    /// 終わりの先を読もうとすると、位置を変えても読めなくなる形式。
    must_stop_at_end: bool,
    /// 次のパケットの位置。
    next: u64,
    /// 復号した音に掛ける倍率。
    gain: f32,
}

/// デシベルを倍率にする。
pub(crate) fn to_ratio(decibels: f32) -> f32 {
    10f32.powf(decibels / 20.0)
}

/// 大きさをそろえるためにファイルに書かれている、デシベルの値。
fn replay_gain(format: &mut dyn FormatReader) -> Option<f32> {
    const NAME: &str = "replaygain_track_gain";
    let metadata = format.metadata();
    let tags = &metadata.current()?.media.tags;
    let tag = tags.iter().find(|tag| tag.raw.key.eq_ignore_ascii_case(NAME))?;
    parse_decibels(&tag.raw.value.to_string())
}

/// `-6.5 dB` のような文字の、数の部分。
fn parse_decibels(text: &str) -> Option<f32> {
    text.split_whitespace()
        .next()?
        .trim_end_matches(['d', 'D', 'b', 'B'])
        .parse()
        .ok()
}

impl Decoder {
    pub fn new(reader: Box<dyn ReadSeek>) -> Result<Self> {
        let stream = media_stream(reader)?;
        let mut format = symphonia::default::get_probe()
            .probe(&Hint::new(), stream, Default::default(), Default::default())
            .map_err(|error| error.to_string())?;
        let recorded = replay_gain(&mut *format);
        let track = format
            .default_track(TrackType::Audio)
            .ok_or("音声が含まれていません")?;
        let parameters = track
            .codec_params
            .as_ref()
            .and_then(|parameters| parameters.audio())
            .ok_or("音声の形式が不明です")?;
        let codec = if parameters.codec == CODEC_ID_OPUS {
            Codec::Opus(Box::new(OpusCodec::new(parameters)?))
        } else {
            let codec = symphonia::default::get_codecs()
                .make_audio_decoder(parameters, &AudioDecoderOptions::default());
            Codec::Symphonia(codec.map_err(|error| error.to_string())?)
        };
        // Ogg の Opus だけは、聞かせない部分も時刻に数えている。
        let delay = if matches!(codec, Codec::Opus(_)) {
            u64::from(track.delay.unwrap_or(0))
        } else {
            0
        };
        Ok(Self {
            delay,
            gain: match parameters.codec {
                CODEC_ID_VORBIS => to_ratio(recorded.unwrap_or(0.0)),
                _ => 1.0,
            },
            must_stop_at_end: format.format_info().short_name == "isomp4",
            next: 0,
            is_sequential: [CODEC_ID_ADPCM_MS, CODEC_ID_ADPCM_IMA_WAV].contains(&parameters.codec),
            track: track.id,
            rate: parameters.sample_rate.ok_or("サンプリング周波数が不明です")?,
            channels: parameters
                .channels
                .as_ref()
                .map_or(2, |channels| channels.count()),
            total: track.num_frames.unwrap_or(0).saturating_sub(delay),
            format,
            codec,
            packet: Vec::new(),
            used: 0,
            wanted: delay,
        })
    }
}

impl Decoder {
    pub fn is_opus(&self) -> bool {
        matches!(self.codec, Codec::Opus(_))
    }

    /// 音の大きさを変える。Opus では、ファイルに書かれている大きさの代わりに使う。
    pub fn amplify(&mut self, decibels: f32) {
        self.gain *= to_ratio(decibels);
        if let Codec::Opus(codec) = &mut self.codec {
            codec.ignore_gain();
        }
    }
}

impl AudioSource for Decoder {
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
        self.packet.clear();
        self.used = 0;
        self.next = position;
        self.wanted = position + self.delay;
        let start = match self.codec {
            _ if self.is_sequential => 0,
            Codec::Opus(_) => self.wanted.saturating_sub(opus::PREROLL),
            Codec::Symphonia(_) => position,
        };
        let to = SeekTo::Timestamp {
            ts: Timestamp::new(start as i64),
            track_id: self.track,
        };
        // 終わりより後ろへ移ったときは失敗し、続きは読めない。
        let _ = self.format.seek(SeekMode::Accurate, to);
        match &mut self.codec {
            Codec::Symphonia(codec) => codec.reset(),
            Codec::Opus(codec) => codec.reset(),
        }
    }

    fn read(&mut self, output: &mut Vec<f32>, frames: usize) -> usize {
        let mut rest = frames * self.channels;
        while rest > 0 {
            if self.used == self.packet.len() && !self.decode_packet() {
                break;
            }
            let count = rest.min(self.packet.len() - self.used);
            output.extend_from_slice(&self.packet[self.used..self.used + count]);
            self.used += count;
            rest -= count;
        }
        frames - rest / self.channels
    }
}

impl Decoder {
    fn decode_packet(&mut self) -> bool {
        self.packet.clear();
        self.used = 0;
        while !(self.must_stop_at_end && self.next >= self.total)
            && let Ok(Some(packet)) = self.format.next_packet()
        {
            if packet.track_id != self.track {
                continue;
            }
            self.next = packet.pts.get().max(0) as u64 + packet.dur.get();
            self.packet.clear();
            match &mut self.codec {
                Codec::Opus(codec) => codec.decode(&packet, &mut self.packet),
                Codec::Symphonia(codec) => match codec.decode(&packet) {
                    Ok(samples) => {
                        self.packet.resize(samples.samples_interleaved(), 0.0);
                        samples.copy_to_slice_interleaved(&mut self.packet);
                    }
                    Err(Error::DecodeError(_)) => {}
                    Err(_) => return false,
                },
            }
            if self.packet.is_empty() {
                continue;
            }
            if self.gain != 1.0 {
                self.packet.iter_mut().for_each(|sample| *sample *= self.gain);
            }
            let start = packet.pts.get().max(0) as u64;
            let skipped = self.wanted.saturating_sub(start) as usize * self.channels;
            if skipped < self.packet.len() {
                self.used = skipped;
                self.wanted = 0;
                return true;
            }
        }
        self.packet.clear();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_decibels() {
        assert_eq!(parse_decibels("-6.50 dB"), Some(-6.5));
        assert_eq!(parse_decibels("+3dB"), Some(3.0));
        assert_eq!(parse_decibels("loud"), None);
        assert!((to_ratio(-20.0) - 0.1).abs() < 1e-6);
    }
}
