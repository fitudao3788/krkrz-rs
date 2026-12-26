//! 本体の、ルール画像の切り替え、ぼかし、画素の形式の変換の関数。式は、本体の C 版と同じ。

use krkrz_graphics::{
    blend::mix_all,
    tables::{DIVIDE, OPACITY},
};
use krkrz_tjs2::Result;

use super::rows::{count, longs, read, words, write, write_longs};
use crate::runtime::{Arguments, HostFunction, with};

// ルール画像による切り替え。

fn init_table(a: &mut Arguments) -> Result<u64> {
    let (table, phase_end, vague) = (a.long(), a.int(), a.int());
    let phase = phase_end.wrapping_sub(vague);
    let values = (0..256).map(|level| {
        if level < phase {
            255
        } else if level >= phase_end {
            0
        } else {
            (255 - (level - phase) * 255 / vague).clamp(0, 255) as u32
        }
    });
    write_longs(table, values)
}

/// 色の成分を、`opacity / 256` の割合で混ぜる。
fn mix_color(first: u32, second: u32, opacity: u32) -> u32 {
    let mix = |mask: u32| {
        let (first, second) = (first & mask, second & mask);
        first.wrapping_add(second.wrapping_sub(first).wrapping_mul(opacity) >> 8) & mask
    };
    mix(0x00ff_00ff) | mix(0x0000_ff00)
}

/// 画素が持つ不透明度の扱い。
#[derive(Clone, Copy, PartialEq)]
enum Alpha {
    None,
    Separate,
    Added,
}

fn universal(alpha: Alpha, is_switch: bool, first: u32, second: u32, opacity: u32) -> u32 {
    match alpha {
        Alpha::None => mix_color(first, second, opacity),
        Alpha::Added => mix_all(first, second, opacity),
        Alpha::Separate => {
            let (under, over) = (first >> 24, second >> 24);
            let under_part = under.wrapping_mul(256_u32.wrapping_sub(opacity)) >> 8;
            let at = ((over.wrapping_mul(opacity) & 0xff00).wrapping_add(under_part) & 0xffff) as usize;
            let color = mix_color(first, second, OPACITY.ratio[at].into());
            // 不透明度の求め方は、区切りのある版とない版で違う。
            let result = if is_switch {
                OPACITY.result[at].into()
            } else {
                under.wrapping_add(over.wrapping_sub(under).wrapping_mul(opacity) >> 8)
            };
            color | result << 24
        }
    }
}

/// 引数は、転送先、2 つの転送元、ルール、混ぜる割合の表、数。`is_switch` なら区切りの値が 2 つ続く。
fn transit(a: &mut Arguments, alpha: Alpha, is_switch: bool) -> Result<u64> {
    let (dest, first, second, rule, table) = (a.long(), a.long(), a.long(), a.long(), a.long());
    let length = count(a);
    let (first_level, second_level) = if is_switch {
        (a.int(), a.int())
    } else {
        (i32::MAX, 0)
    };
    let (first, second, rule) = (longs(first, length), longs(second, length), read(rule, length));
    let table = longs(table, 256);
    let pixels = (0..length).map(|index| {
        let level = i32::from(rule[index]);
        if level >= first_level {
            first[index]
        } else if level < second_level {
            second[index]
        } else {
            let opacity = table[level as usize];
            universal(alpha, is_switch, first[index], second[index], opacity)
        }
    });
    write_longs(dest, pixels)
}

// 線形補間。

fn average(first: u32, second: u32) -> u32 {
    (first & second) + (((first ^ second) & 0xfefe_fefe) >> 1)
}

/// 横に 2 倍へ伸ばす。`step` は、転送元を進む向き。
fn double_row(a: &mut Arguments, step: i32) -> Result<u64> {
    let (dest, length, source) = (a.long(), count(a), a.long());
    let pixel = |index: i32| {
        let address = source.wrapping_add_signed(index * step * 4);
        with(|runtime| runtime.memory().long(address))
    };
    let pairs = length.saturating_sub(1) / 2;
    let mut row = Vec::with_capacity(length);
    for index in 0..pairs as i32 {
        row.extend([pixel(index), average(pixel(index), pixel(index + 1))]);
    }
    row.resize(length, pixel(pairs as i32));
    write_longs(dest, row)
}

// 箱形のぼかし。

/// 引数は、転送先、和、加える値、引く値、割る数、画素の数。`WIDE` なら和は 32 ビット。
fn box_blur<const WIDE: bool, const DIVIDED: bool>(a: &mut Arguments) -> Result<u64> {
    let (dest, sum, add, sub) = (a.long(), a.long(), a.long(), a.long());
    let (number, length) = (a.int(), count(a));
    if number == 0 {
        return Ok(0);
    }
    let load = |address, size| {
        if WIDE {
            longs(address, size)
        } else {
            words(address, size).into_iter().map(u32::from).collect()
        }
    };
    let (mut sums, add, sub) = (load(sum, 4), load(add, length * 4), load(sub, length * 4));
    let (half, reciprocal) = (number >> 1, (1 << 16) / number);
    let average = |sum: u32| {
        let sum = (sum as i32).wrapping_add(half);
        if WIDE {
            (sum / number) as u32
        } else {
            (sum.wrapping_mul(reciprocal) >> 16) as u32
        }
    };
    let mut row = Vec::with_capacity(length);
    for index in 0..length {
        let values: [u32; 4] = std::array::from_fn(|part| average(sums[part]));
        let [blue, green, red, alpha] = values;
        let colors = [blue, green, red].map(|value| {
            if DIVIDED {
                DIVIDE[((alpha << 8 | value & 0xff) & 0xffff) as usize].into()
            } else {
                value
            }
        });
        let [blue, green, red] = colors;
        row.push(
            blue.wrapping_add(green << 8)
                .wrapping_add(red << 16)
                .wrapping_add(alpha << 24),
        );
        for part in 0..4 {
            let change = add[index * 4 + part].wrapping_sub(sub[index * 4 + part]);
            sums[part] = sums[part].wrapping_add(change);
            if !WIDE {
                sums[part] &= 0xffff;
            }
        }
    }
    if WIDE {
        write_longs(sum, sums)?;
    } else {
        let bytes: Vec<u8> = sums.iter().flat_map(|sum| (*sum as u16).to_le_bytes()).collect();
        write(sum, &bytes)?;
    }
    write_longs(dest, row)
}

// 画素の形式の変換。

/// パレットの番号などを、`BITS` ビットずつ上の桁から取り出す。
fn indices<const BITS: usize>(address: u32, length: usize) -> impl Iterator<Item = usize> {
    let bytes = read(address, (length * BITS).div_ceil(8));
    (0..length).map(move |index| {
        let shift = 8 - BITS - index * BITS % 8;
        usize::from(bytes[index * BITS / 8]) >> shift & ((1 << BITS) - 1)
    })
}

/// 引数は、転送先、番号の並び、数、パレット (あれば)。`WIDE` なら転送先は 32 ビット。
fn expand<const BITS: usize, const WIDE: bool, const PALETTE: bool>(a: &mut Arguments) -> Result<u64> {
    let (dest, source, length) = (a.long(), a.long(), count(a));
    let palette = if PALETTE {
        longs(a.long(), 1 << BITS)
    } else {
        (0..1 << BITS).collect()
    };
    let values = indices::<BITS>(source, length).map(|index| palette[index]);
    if WIDE {
        write_longs(dest, values)
    } else {
        let mut row: Vec<u8> = values.map(|value| value as u8).collect();
        if BITS == 4 {
            // 本体は、奇数個のときの最後の画素を書かない。
            row.truncate(length & !1);
        }
        write(dest, &row)
    }
}

fn gray(red: u32, green: u32, blue: u32) -> u8 {
    ((blue * 19 + green * 183 + red * 54) >> 8) as u8
}

/// 引数は、転送先、転送元、数。`load` は、`size` バイトの画素を読む。
fn convert(
    a: &mut Arguments,
    size: usize,
    load: fn(&[u8]) -> u32,
    to_gray: Option<fn(u32) -> u8>,
) -> Result<u64> {
    let (dest, source, length) = (a.long(), a.long(), count(a));
    let bytes = read(source, length * size);
    let pixels = bytes.chunks_exact(size).map(load);
    match to_gray {
        Some(to_gray) => write(dest, &pixels.map(to_gray).collect::<Vec<_>>()),
        None => write_longs(dest, pixels),
    }
}

fn word(bytes: &[u8]) -> u32 {
    u16::from_le_bytes([bytes[0], bytes[1]]).into()
}

fn triple(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0])
}

fn long(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn gray_of_color(color: u32) -> u8 {
    gray(color >> 16 & 0xff, color >> 8 & 0xff, color & 0xff)
}

fn gray_of_15(color: u32) -> u8 {
    (((color & 0x7c00) * 56 + (color & 0x03e0) * (187 << 5) + (color & 0x001f) * (21 << 10)) >> 15) as u8
}

fn color_of_15(bytes: &[u8]) -> u32 {
    let color = word(bytes);
    let (red, green, blue) = (color & 0x7c00, color & 0x03e0, color & 0x001f);
    0xff00_0000
        + (red << 9)
        + ((red & 0x7000) << 4)
        + (green << 6)
        + ((green & 0x0380) << 1)
        + (blue << 3)
        + (blue >> 2)
}

fn divided_by_alpha(bytes: &[u8]) -> u32 {
    let color = long(bytes);
    let part = |shift: u32| {
        let at = (color >> 24 << 8 | color >> shift & 0xff) as usize;
        u32::from(DIVIDE[at]) << shift
    };
    color & 0xff00_0000 | part(16) | part(8) | part(0)
}

/// 色が `key` でない画素を、不透明にする。
fn key_alpha(a: &mut Arguments) -> Result<u64> {
    let (dest, length, key) = (a.long(), count(a), a.long());
    let pixels = longs(dest, length).into_iter().map(|pixel| {
        let color = pixel & 0x00ff_ffff;
        if color == key { color } else { color | 0xff00_0000 }
    });
    write_longs(dest, pixels)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    (
        "void ::TVPInitUnivTransBlendTable(tjs_uint32 *,tjs_int,tjs_int)",
        init_table,
    ),
    (
        "void ::TVPInitUnivTransBlendTable_d(tjs_uint32 *,tjs_int,tjs_int)",
        init_table,
    ),
    (
        "void ::TVPInitUnivTransBlendTable_a(tjs_uint32 *,tjs_int,tjs_int)",
        init_table,
    ),
    (
        "void ::TVPUnivTransBlend(tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,const tjs_uint8 *,const tjs_uint32 *,tjs_int)",
        |a| transit(a, Alpha::None, false),
    ),
    (
        "void ::TVPUnivTransBlend_switch(tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,const tjs_uint8 *,const tjs_uint32 *,tjs_int,tjs_int,tjs_int)",
        |a| transit(a, Alpha::None, true),
    ),
    (
        "void ::TVPUnivTransBlend_d(tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,const tjs_uint8 *,const tjs_uint32 *,tjs_int)",
        |a| transit(a, Alpha::Separate, false),
    ),
    (
        "void ::TVPUnivTransBlend_switch_d(tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,const tjs_uint8 *,const tjs_uint32 *,tjs_int,tjs_int,tjs_int)",
        |a| transit(a, Alpha::Separate, true),
    ),
    (
        "void ::TVPUnivTransBlend_a(tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,const tjs_uint8 *,const tjs_uint32 *,tjs_int)",
        |a| transit(a, Alpha::Added, false),
    ),
    (
        "void ::TVPUnivTransBlend_switch_a(tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,const tjs_uint8 *,const tjs_uint32 *,tjs_int,tjs_int,tjs_int)",
        |a| transit(a, Alpha::Added, true),
    ),
    (
        "void ::TVPFastLinearInterpH2F(tjs_uint32 *,tjs_int,const tjs_uint32 *)",
        |a| double_row(a, 1),
    ),
    (
        "void ::TVPFastLinearInterpH2B(tjs_uint32 *,tjs_int,const tjs_uint32 *)",
        |a| double_row(a, -1),
    ),
    (
        "void ::TVPFastLinearInterpV2(tjs_uint32 *,tjs_int,const tjs_uint32 *,const tjs_uint32 *)",
        |a| {
            let (dest, length) = (a.long(), count(a));
            let (first, second) = (longs(a.long(), length), longs(a.long(), length));
            write_longs(dest, first.into_iter().zip(second).map(|(x, y)| average(x, y)))
        },
    ),
    (
        "void ::TVPDoBoxBlurAvg16(tjs_uint32 *,tjs_uint16 *,const tjs_uint16 *,const tjs_uint16 *,tjs_int,tjs_int)",
        box_blur::<false, false>,
    ),
    (
        "void ::TVPDoBoxBlurAvg16_d(tjs_uint32 *,tjs_uint16 *,const tjs_uint16 *,const tjs_uint16 *,tjs_int,tjs_int)",
        box_blur::<false, true>,
    ),
    (
        "void ::TVPDoBoxBlurAvg32(tjs_uint32 *,tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,tjs_int,tjs_int)",
        box_blur::<true, false>,
    ),
    (
        "void ::TVPDoBoxBlurAvg32_d(tjs_uint32 *,tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,tjs_int,tjs_int)",
        box_blur::<true, true>,
    ),
    (
        "void ::TVPBLExpand1BitTo8BitPal(tjs_uint8 *,const tjs_uint8 *,tjs_int,const tjs_uint32 *)",
        expand::<1, false, true>,
    ),
    (
        "void ::TVPBLExpand1BitTo8Bit(tjs_uint8 *,const tjs_uint8 *,tjs_int)",
        expand::<1, false, false>,
    ),
    (
        "void ::TVPBLExpand1BitTo32BitPal(tjs_uint32 *,const tjs_uint8 *,tjs_int,const tjs_uint32 *)",
        expand::<1, true, true>,
    ),
    (
        "void ::TVPBLExpand4BitTo8BitPal(tjs_uint8 *,const tjs_uint8 *,tjs_int,const tjs_uint32 *)",
        expand::<4, false, true>,
    ),
    (
        "void ::TVPBLExpand4BitTo8Bit(tjs_uint8 *,const tjs_uint8 *,tjs_int)",
        expand::<4, false, false>,
    ),
    (
        "void ::TVPBLExpand4BitTo32BitPal(tjs_uint32 *,const tjs_uint8 *,tjs_int,const tjs_uint32 *)",
        expand::<4, true, true>,
    ),
    (
        "void ::TVPBLExpand8BitTo8BitPal(tjs_uint8 *,const tjs_uint8 *,tjs_int,const tjs_uint32 *)",
        expand::<8, false, true>,
    ),
    (
        "void ::TVPBLExpand8BitTo32BitPal(tjs_uint32 *,const tjs_uint8 *,tjs_int,const tjs_uint32 *)",
        expand::<8, true, true>,
    ),
    (
        "void ::TVPExpand8BitTo32BitGray(tjs_uint32 *,const tjs_uint8 *,tjs_int)",
        |a| convert(a, 1, |bytes| 0xff00_0000 + u32::from(bytes[0]) * 0x01_0101, None),
    ),
    (
        "void ::TVPBLConvert15BitTo8Bit(tjs_uint8 *,const tjs_uint16 *,tjs_int)",
        |a| convert(a, 2, word, Some(gray_of_15)),
    ),
    (
        "void ::TVPBLConvert15BitTo32Bit(tjs_uint32 *,const tjs_uint16 *,tjs_int)",
        |a| convert(a, 2, color_of_15, None),
    ),
    (
        "void ::TVPBLConvert24BitTo8Bit(tjs_uint8 *,const tjs_uint8 *,tjs_int)",
        |a| convert(a, 3, triple, Some(gray_of_color)),
    ),
    (
        "void ::TVPBLConvert24BitTo32Bit(tjs_uint32 *,const tjs_uint8 *,tjs_int)",
        |a| convert(a, 3, |bytes| 0xff00_0000 + triple(bytes), None),
    ),
    (
        "void ::TVPConvert24BitTo32Bit(tjs_uint32 *,const tjs_uint8 *,tjs_int)",
        |a| convert(a, 3, |bytes| 0xff00_0000 + triple(bytes), None),
    ),
    (
        "void ::TVPBLConvert32BitTo8Bit(tjs_uint8 *,const tjs_uint32 *,tjs_int)",
        |a| convert(a, 4, long, Some(gray_of_color)),
    ),
    (
        "void ::TVPBLConvert32BitTo32Bit_NoneAlpha(tjs_uint32 *,const tjs_uint32 *,tjs_int)",
        |a| convert(a, 4, |bytes| long(bytes) | 0xff00_0000, None),
    ),
    (
        "void ::TVPBLConvert32BitTo32Bit_MulAddAlpha(tjs_uint32 *,const tjs_uint32 *,tjs_int)",
        |a| convert(a, 4, long, None),
    ),
    (
        "void ::TVPBLConvert32BitTo32Bit_AddAlpha(tjs_uint32 *,const tjs_uint32 *,tjs_int)",
        |a| convert(a, 4, divided_by_alpha, None),
    ),
    (
        "void ::TVPMakeAlphaFromKey(tjs_uint32 *,tjs_int,tjs_uint32)",
        key_alpha,
    ),
];
