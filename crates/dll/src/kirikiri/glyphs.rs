//! 本体の、文字を描く関数。色の塗り付け、不透明度の削除、縁取りのぼかし。式は、本体の C 版と同じ。

use krkrz_graphics::tables::OPACITY;
use krkrz_tjs2::Result;

use super::rows::{count, longs, read, write, write_longs};
use crate::runtime::{Arguments, HostFunction};

/// 色の塗り方。
#[derive(Clone, Copy, PartialEq)]
enum Surface {
    Opaque,
    HoldAlpha,
    Alpha,
    AddAlpha,
}

/// バイトごとに、上限で止めて足す。
fn saturated_add(first: u32, second: u32) -> u32 {
    let carry = ((first & second) + (((first ^ second) >> 1) & 0x7f7f_7f7f)) & 0x8080_8080;
    let full = (carry << 1).wrapping_sub(carry >> 7);
    first.wrapping_add(second).wrapping_sub(full) | full
}

/// 乗算済みの画素へ、不透明度 `opacity` の乗算済みの色を重ねる。
pub fn over_added(dest: u32, opacity: u32, color: u32) -> u32 {
    let under = dest >> 24;
    let mut alpha = under + opacity - ((under * opacity) >> 8);
    alpha -= alpha >> 8;
    let rest = opacity ^ 0xff;
    let scaled = ((((dest & 0x00ff_00ff) * rest) >> 8) & 0x00ff_00ff)
        + ((((dest & 0x0000_ff00) * rest) >> 8) & 0x0000_ff00);
    (alpha << 24).wrapping_add(saturated_add(scaled, color))
}

/// 不透明度を持つ転送先の、色を混ぜる割合と重ねた後の不透明度。濃さは `0..=1 << BITS`。
fn blend_on_alpha<const BITS: u32>(level: u32, under: u32) -> (u32, u32) {
    if BITS == 8 {
        let at = ((level << 8 | under) & 0xffff) as usize;
        return (OPACITY.ratio[at].into(), OPACITY.result[at].into());
    }
    let ratio = if under == 0 {
        255
    } else {
        let (under, over) = (
            (f64::from(under) / 255.0) as f32,
            (f64::from(level) / 64.0) as f32,
        );
        let ratio = over / under;
        let ratio = ratio / (1.0 - f64::from(over) + f64::from(ratio)) as f32;
        ((ratio * 255.0) as i32).min(255) as u32
    };
    let over = (level * 4).min(255);
    (ratio, 255 - (255 - under) * (255 - over) / 255)
}

/// 色の成分を、`opacity / (1 << BITS)` の割合で近づける。
fn toward<const BITS: u32>(dest: u32, color: u32, opacity: u32) -> u32 {
    let mix = |mask: u32| {
        let (dest, color) = (dest & mask, color & mask);
        dest.wrapping_add(color.wrapping_sub(dest).wrapping_mul(opacity) >> BITS) & mask
    };
    mix(0x00ff_00ff) | mix(0x0000_ff00)
}

/// 引数は、転送先、濃さ、数、色、(`WITH_OPACITY` なら) 不透明度。濃さは `0..=1 << BITS`。
fn color_map<const BITS: u32, const SURFACE: u8, const WITH_OPACITY: bool>(a: &mut Arguments) -> Result<u64> {
    let (dest, source, length, color) = (a.long(), a.long(), count(a), a.long());
    let opacity = if WITH_OPACITY { a.long() } else { 256 };
    let surface = [
        Surface::Opaque,
        Surface::HoldAlpha,
        Surface::Alpha,
        Surface::AddAlpha,
    ][usize::from(SURFACE)];
    let shape = read(source, length);
    let pixels = longs(dest, length).into_iter().zip(shape).map(|(pixel, level)| {
        let level = u32::from(level);
        let scaled = if WITH_OPACITY {
            level.wrapping_mul(opacity) >> 8
        } else {
            level
        };
        match surface {
            Surface::Opaque => toward::<BITS>(pixel, color, scaled),
            Surface::HoldAlpha => toward::<BITS>(pixel, color, scaled) | pixel & 0xff00_0000,
            Surface::Alpha => {
                let (ratio, alpha) = blend_on_alpha::<BITS>(scaled, pixel >> 24);
                toward::<8>(pixel, color, ratio) | alpha << 24
            }
            Surface::AddAlpha => {
                let part = |mask: u32| (scaled.wrapping_mul(color & mask) >> BITS) & mask;
                let source = part(0x00ff_00ff) + part(0x0000_ff00);
                let mut alpha = scaled << (8 - BITS);
                alpha -= alpha >> 8;
                over_added(pixel, alpha, source)
            }
        }
    });
    write_longs(dest, pixels)
}

/// 引数は、転送先、削る濃さ、数、(`WITH_OPACITY` なら) 不透明度。濃さは `0..=1 << BITS`。
fn remove_opacity<const BITS: u32, const WITH_OPACITY: bool>(a: &mut Arguments) -> Result<u64> {
    let (dest, source, length) = (a.long(), a.long(), count(a));
    let strength = if WITH_OPACITY {
        let strength = a.long();
        strength.wrapping_add(u32::from(strength > 127))
    } else {
        1
    };
    // 不透明度を掛けると、残す割合の桁が 8 ビット増える。
    let bits = if WITH_OPACITY { BITS + 8 } else { BITS };
    let full = match bits {
        8 => 255,
        16 => 65535,
        _ => 1 << bits,
    };
    let shape = read(source, length);
    let pixels = longs(dest, length).into_iter().zip(shape).map(|(pixel, level)| {
        let rest = u32::wrapping_sub(full, u32::from(level).wrapping_mul(strength));
        let product = (pixel >> 24).wrapping_mul(rest);
        // 積は `8 + bits` ビットなので、上の 8 ビットを不透明度の位置へ動かす。
        let alpha = if bits <= 24 {
            product << (24 - bits)
        } else {
            product >> (bits - 24)
        };
        (pixel & 0x00ff_ffff).wrapping_add(alpha & 0xff00_0000)
    });
    write_longs(dest, pixels)
}

/// `source` の濃さに `level / (1 << 18)` を掛けて、`dest` へ置くか足す。
fn blur_row<const CAP: i32>(dest: &mut [u8], source: &[u8], level: i32, is_added: bool) {
    for (dest, source) in dest.iter_mut().zip(source) {
        let base = if is_added { i32::from(*dest) } else { 0 };
        let value = base + (i32::from(*source).wrapping_mul(level) >> 18);
        *dest = value.min(CAP) as u8;
    }
}

/// 引数は、転送先、濃さ、数、倍率。
fn blur_line<const CAP: i32, const ADDED: bool>(a: &mut Arguments) -> Result<u64> {
    let (dest, source, length, level) = (a.long(), a.long(), count(a), a.int());
    let (mut row, source) = (read(dest, length), read(source, length));
    blur_row::<CAP>(&mut row, &source, level, ADDED);
    write(dest, &row)
}

/// 本体の、整数だけで求める斜めの長さ。
fn distance(x: i32, y: i32) -> i32 {
    let (long, short) = (x.abs().max(y.abs()), x.abs().min(y.abs()));
    let scaled = short + (short >> 1);
    long - (long >> 5) - (long >> 7) + (scaled >> 2) + (scaled >> 6)
}

/// 引数は、転送先 (行の長さ、幅、高さ)、転送元 (行の長さ、幅、高さ)、ぼかす幅と強さ。
fn blur_image<const CAP: i32>(a: &mut Arguments) -> Result<u64> {
    let (dest, dest_pitch, _, dest_height) = (a.long(), a.int(), a.int(), a.int());
    let (source, source_pitch, width, height) = (a.long(), a.int(), a.int(), a.int());
    let (radius, strength) = (a.int(), a.int());
    let size = dest_pitch.saturating_mul(dest_height).max(0) as usize;
    let weights: Vec<(i32, i32, i32)> = (-radius..=radius)
        .flat_map(|y| (-radius..=radius).map(move |x| (x, y, radius - distance(x, y) + 1)))
        .filter(|(_, _, weight)| *weight >= 1)
        .collect();
    let sum: i32 = weights.iter().map(|(_, _, weight)| weight).sum();
    let unit = if sum == 0 { 1 << 18 } else { (1 << 18) / sum };
    let rows: Vec<Vec<u8>> = (0..height.max(0))
        .map(|line| {
            let address = source.wrapping_add_signed(line.wrapping_mul(source_pitch));
            read(address, width.max(0) as usize)
        })
        .collect();
    let mut image = vec![0; size];
    for (x, y, weight) in weights {
        let level = weight.wrapping_mul(unit).wrapping_mul(strength) >> 8;
        for (line, row) in rows.iter().enumerate() {
            let at = (y + line as i32 + radius) * dest_pitch + x + radius;
            if let Some(dest) = image.get_mut(at.max(0) as usize..) {
                blur_row::<CAP>(dest, row, level, true);
            }
        }
    }
    write(dest, &image)
}

/// 色塗りの関数の名前と型。`opacity` 付きは、不透明度の引数が増える。
macro_rules! color_maps {
    ($(($name:literal, $bits:literal, $surface:literal, $with_opacity:tt)),* $(,)?) => {
        [$((
            concat!(
                "void ::", $name,
                color_maps!(@arguments $with_opacity)
            ),
            color_map::<$bits, $surface, $with_opacity> as HostFunction,
        )),*]
    };
    (@arguments false) => { "(tjs_uint32 *,const tjs_uint8 *,tjs_int,tjs_uint32)" };
    (@arguments true) => { "(tjs_uint32 *,const tjs_uint8 *,tjs_int,tjs_uint32,tjs_int)" };
}

pub const COLOR_MAPS: &[(&str, HostFunction)] = &color_maps![
    ("TVPApplyColorMap", 8, 0, false),
    ("TVPApplyColorMap_o", 8, 0, true),
    ("TVPApplyColorMap_HDA", 8, 1, false),
    ("TVPApplyColorMap_HDA_o", 8, 1, true),
    ("TVPApplyColorMap_d", 8, 2, false),
    ("TVPApplyColorMap_do", 8, 2, true),
    ("TVPApplyColorMap_a", 8, 3, false),
    ("TVPApplyColorMap_ao", 8, 3, true),
    ("TVPApplyColorMap65", 6, 0, false),
    ("TVPApplyColorMap65_o", 6, 0, true),
    ("TVPApplyColorMap65_HDA", 6, 1, false),
    ("TVPApplyColorMap65_HDA_o", 6, 1, true),
    ("TVPApplyColorMap65_d", 6, 2, false),
    ("TVPApplyColorMap65_do", 6, 2, true),
    ("TVPApplyColorMap65_a", 6, 3, false),
    ("TVPApplyColorMap65_ao", 6, 3, true),
];

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    (
        "void ::TVPRemoveOpacity(tjs_uint32 *,const tjs_uint8 *,tjs_int)",
        remove_opacity::<8, false>,
    ),
    (
        "void ::TVPRemoveOpacity_o(tjs_uint32 *,const tjs_uint8 *,tjs_int,tjs_int)",
        remove_opacity::<8, true>,
    ),
    (
        "void ::TVPRemoveOpacity65(tjs_uint32 *,const tjs_uint8 *,tjs_int)",
        remove_opacity::<6, false>,
    ),
    (
        "void ::TVPRemoveOpacity65_o(tjs_uint32 *,const tjs_uint8 *,tjs_int,tjs_int)",
        remove_opacity::<6, true>,
    ),
    (
        "void ::TVPChBlurMulCopy(tjs_uint8 *,const tjs_uint8 *,tjs_int,tjs_int)",
        blur_line::<255, false>,
    ),
    (
        "void ::TVPChBlurAddMulCopy(tjs_uint8 *,const tjs_uint8 *,tjs_int,tjs_int)",
        blur_line::<255, true>,
    ),
    (
        "void ::TVPChBlurMulCopy65(tjs_uint8 *,const tjs_uint8 *,tjs_int,tjs_int)",
        blur_line::<64, false>,
    ),
    (
        "void ::TVPChBlurAddMulCopy65(tjs_uint8 *,const tjs_uint8 *,tjs_int,tjs_int)",
        blur_line::<64, true>,
    ),
    (
        "void ::TVPChBlurCopy(tjs_uint8 *,tjs_int,tjs_int,tjs_int,const tjs_uint8 *,tjs_int,tjs_int,tjs_int,tjs_int,tjs_int)",
        blur_image::<255>,
    ),
    (
        "void ::TVPChBlurCopy65(tjs_uint8 *,tjs_int,tjs_int,tjs_int,const tjs_uint8 *,tjs_int,tjs_int,tjs_int,tjs_int,tjs_int)",
        blur_image::<64>,
    ),
];
