//! Opus の復号。

use opus_decoder::OpusMultistreamDecoder;
use symphonia::core::{codecs::audio::AudioCodecParameters, packet::Packet};

use crate::{Result, decoder::to_ratio};

pub const RATE: u32 = 48_000;
/// 途中から読み始めるときに、これだけ前から復号すると音が安定する。
pub const PREROLL: u64 = 3840;
const MAX_FRAMES: usize = 5760;

pub struct OpusCodec {
    decoder: OpusMultistreamDecoder,
    channels: usize,
    gain: f32,
    buffer: Vec<f32>,
}

impl OpusCodec {
    pub fn new(parameters: &AudioCodecParameters) -> Result<Self> {
        let head = parameters
            .extra_data
            .as_deref()
            .filter(|head| head.len() >= 19)
            .ok_or("Opus の情報がありません")?;
        let channels = usize::from(head[9]);
        let gain = to_ratio(f32::from(i16::from_le_bytes([head[16], head[17]])) / 256.0);
        let coupled = [(channels - 1).min(1) as u8, 0, 1];
        let (streams, pairs, mapping) = match head[18] {
            0 if (1..=2).contains(&channels) => (1, coupled[0], &coupled[1..=channels]),
            _ => {
                let mapping = head
                    .get(21..21 + channels)
                    .ok_or("Opus のチャンネルの情報がありません")?;
                (head[19], head[20], mapping)
            }
        };
        let decoder = OpusMultistreamDecoder::new(RATE, channels, streams.into(), pairs.into(), mapping);
        let decoder = decoder.map_err(|error| format!("Opus: {error:?}"))?;
        Ok(Self {
            decoder,
            channels,
            gain,
            buffer: vec![0.0; MAX_FRAMES * channels],
        })
    }

    /// 復号して `output` に置く。壊れていれば空になる。
    pub fn decode(&mut self, packet: &Packet, output: &mut Vec<f32>) {
        let frames = self
            .decoder
            .decode_float(&packet.data, &mut self.buffer, false)
            .unwrap_or(0);
        let start = packet.trim_start.get() as usize;
        let end = frames.saturating_sub(packet.trim_end.get() as usize);
        if start < end {
            let samples = &self.buffer[start * self.channels..end * self.channels];
            output.extend(samples.iter().map(|sample| sample * self.gain));
        }
    }

    pub fn ignore_gain(&mut self) {
        self.gain = 1.0;
    }

    pub fn reset(&mut self) {
        self.decoder.reset();
    }
}
