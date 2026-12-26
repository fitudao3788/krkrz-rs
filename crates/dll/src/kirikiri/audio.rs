//! 音声の形式の変換と、動画コーデックの登録。

use krkrz_tjs2::Result;

use super::rows;
use crate::runtime::{Arguments, HostFunction};

/// 変換する PCM の形式。
#[derive(Clone, Copy)]
struct Format {
    channels: usize,
    bytes_per_sample: usize,
    valid_bits: u32,
    is_float: bool,
}

/// `channels, bytespersample, bitspersample, isfloat` の引数。
fn format_arguments(a: &mut Arguments) -> Format {
    Format {
        channels: rows::count(a),
        bytes_per_sample: rows::count(a),
        valid_bits: a.long(),
        is_float: a.flag(),
    }
}

/// `tTVPWaveFormat` を読む。
fn wave_format(address: u32) -> Format {
    let fields = rows::longs(address, 10);
    Format {
        channels: fields[1] as usize,
        valid_bits: fields[2],
        bytes_per_sample: fields[3] as usize,
        is_float: fields[9] & 0xff != 0,
    }
}

/// 使わない下位のビットを消す。
fn mask(width: u32, valid_bits: u32) -> i32 {
    let unused = width.saturating_sub(valid_bits).min(31);
    (!0u32 << unused) as i32
}

/// 整数の 1 つの値を、上に詰めた 32 ビットにする。
fn widen(sample: &[u8], valid_bits: u32) -> i32 {
    match *sample {
        // 原作は、8 ビットを符号付きとして読んでから 128 を引く。
        [byte] => (i32::from(byte as i8) - 0x80) << 24,
        [low, high] => (i32::from(i16::from_le_bytes([low, high])) & mask(16, valid_bits)) << 16,
        [low, middle, high] => (i32::from_le_bytes([0, low, middle, high]) >> 8 & mask(24, valid_bits)) << 8,
        [a, b, c, d] => i32::from_le_bytes([a, b, c, d]) & mask(32, valid_bits),
        _ => 0,
    }
}

fn floats(address: u32, count: usize) -> Vec<f32> {
    rows::longs(address, count)
        .into_iter()
        .map(f32::from_bits)
        .collect()
}

fn round_to_word(value: f32) -> i16 {
    let value = f64::from(value);
    let rounded = if value > 0.0 { value + 0.5 } else { value - 0.5 };
    (rounded as i32).clamp(-32768, 32767) as i16
}

fn convert_to_words(output: u32, input: u32, format: Format, count: usize, is_downmix: bool) -> Result<u64> {
    let channels = format.channels.max(1);
    let total = channels * count;
    let is_mixing = is_downmix && (channels > 1 || format.is_float);
    let words: Vec<i16> = if format.is_float {
        let samples = floats(input, total);
        if is_mixing {
            let scale = 32768.0 / channels as f32;
            let mixed = samples
                .chunks(channels)
                .map(|frame| frame.iter().map(|sample| sample * scale).sum());
            mixed.map(round_to_word).collect()
        } else {
            // 混ぜないときの倍率は 32767。
            samples
                .iter()
                .map(|sample| round_to_word(sample * 32767.0))
                .collect()
        }
    } else {
        let size = format.bytes_per_sample;
        if !(1..=4).contains(&size) {
            return Ok(0);
        }
        let bytes = rows::read(input, total * size);
        let samples = bytes
            .chunks(size)
            .map(|sample| widen(sample, format.valid_bits) >> 16);
        if is_mixing {
            let samples: Vec<i32> = samples.collect();
            let mixed = samples.chunks(channels).map(|frame| {
                let sum: i32 = frame.iter().map(|sample| i32::from(*sample as i16)).sum();
                (sum / channels as i32) as i16
            });
            mixed.collect()
        } else {
            samples.map(|sample| sample as i16).collect()
        }
    };
    rows::write_words(output, words.into_iter().map(|word| word as u16))
}

fn convert_to_floats(output: u32, input: u32, format: Format, count: usize) -> Result<u64> {
    let total = format.channels * count;
    if format.is_float {
        let samples = rows::read(input, total * 4);
        return rows::write(output, &samples);
    }
    let size = format.bytes_per_sample;
    if !(1..=4).contains(&size) {
        return Ok(0);
    }
    let bytes = rows::read(input, total * size);
    let samples = bytes.chunks(size).map(|sample| {
        let value = match *sample {
            [byte] => f64::from(i32::from(byte as i8) - 0x80) / 128.0,
            // 原作は、有効なビットが 16 より少ないと、符号を落とす。
            [low, high] if format.valid_bits != 16 => {
                let kept = u16::from_le_bytes([low, high]) & mask(16, format.valid_bits) as u16;
                f64::from(kept) / 32768.0
            }
            // 原作は 32 ビットを `1 << 31` (負の数) で割るので、符号が反転する。
            [_, _, _, _] => f64::from(widen(sample, format.valid_bits)) / f64::from(i32::MIN),
            _ => f64::from(widen(sample, format.valid_bits)) / f64::from(1u32 << 31),
        };
        (value as f32).to_bits()
    });
    rows::write_longs(output, samples)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    (
        "void ::TVPConvertPCMTo16bits(tjs_int16 *,const void *,const tTVPWaveFormat &,tjs_int,bool)",
        |a| {
            let (output, input, format) = (a.long(), a.long(), a.long());
            let (count, is_downmix) = (rows::count(a), a.flag());
            convert_to_words(output, input, wave_format(format), count, is_downmix)
        },
    ),
    (
        "void ::TVPConvertPCMTo16bits(tjs_int16 *,const void *,tjs_int,tjs_int,tjs_int,bool,tjs_int,bool)",
        |a| {
            let (output, input) = (a.long(), a.long());
            let format = format_arguments(a);
            let (count, is_downmix) = (rows::count(a), a.flag());
            convert_to_words(output, input, format, count, is_downmix)
        },
    ),
    (
        "void ::TVPConvertPCMToFloat(float *,const void *,const tTVPWaveFormat &,tjs_int)",
        |a| {
            let (output, input, format) = (a.long(), a.long(), a.long());
            let count = rows::count(a);
            convert_to_floats(output, input, wave_format(format), count)
        },
    ),
    (
        "void ::TVPConvertPCMToFloat(float *,const void *,tjs_int,tjs_int,tjs_int,bool,tjs_int)",
        |a| {
            let (output, input) = (a.long(), a.long());
            let format = format_arguments(a);
            let count = rows::count(a);
            convert_to_floats(output, input, format, count)
        },
    ),
    // DirectShow は使えないので、登録は受け付けるだけにする。
    (
        "void ::TVPRegisterDSVideoCodec(const ttstr &,void *,tTVPCreateDSFilter,tTVPCreateDSFilter,tTVPCreateDSFilter,void *)",
        |_| Ok(0),
    ),
    (
        "void ::TVPUnregisterDSVideoCodec(const ttstr &,void *,tTVPCreateDSFilter,tTVPCreateDSFilter,tTVPCreateDSFilter,void *)",
        |_| Ok(0),
    ),
];
