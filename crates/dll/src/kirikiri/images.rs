//! 本体の、画像の加工の関数。塗り、和、色の調整、並べ替え、減色。式は、本体の C 版と同じ。

use krkrz_graphics::tables::{DIVIDE, OPACITY};
use krkrz_tjs2::Result;

use super::{
    glyphs::over_added,
    rows::{count, longs, read, words, write, write_longs, write_words},
};
use crate::runtime::{Arguments, HostFunction, with};

/// 色に `factor / 256` を掛ける。不透明度の位置は 0 になる。
fn scaled_color(color: u32, factor: u32) -> u32 {
    let green = (color & 0x0000_ff00).wrapping_mul(factor) & 0x00ff_0000;
    let others = (color & 0x00ff_00ff).wrapping_mul(factor) & 0xff00_ff00;
    green.wrapping_add(others) >> 8
}

/// `dest` の数だけ、画素を書き換える。
fn update(dest: u32, length: usize, pixel: impl Fn(u32) -> u32) -> Result<u64> {
    let pixels = longs(dest, length).into_iter().map(pixel);
    write_longs(dest, pixels)
}

// 1 色の塗り。

/// 色の成分を、`opacity / 256` の割合で近づける。
fn toward(dest: u32, color: u32, opacity: u32) -> u32 {
    let mix = |mask: u32| {
        let (dest, color) = (dest & mask, color & mask);
        dest.wrapping_add(color.wrapping_sub(dest).wrapping_mul(opacity) >> 8) & mask
    };
    mix(0x00ff_00ff) | mix(0x0000_ff00)
}

/// 引数は、転送先、数、色、不透明度。
fn fill(a: &mut Arguments, pixel: impl Fn(u32, u32, u32) -> u32) -> Result<u64> {
    let (dest, length, color, opacity) = (a.long(), count(a), a.long(), a.long());
    update(dest, length, |under| pixel(under, color, opacity))
}

fn fill_opaque(under: u32, color: u32, opacity: u32) -> u32 {
    let rest = 255_u32.wrapping_sub(opacity);
    let mix = |mask: u32| {
        let sum = (under & mask).wrapping_mul(rest);
        (sum.wrapping_add((color & mask).wrapping_mul(opacity)) >> 8) & mask
    };
    (under & 0xff00_0000) + mix(0x00ff_00ff) + mix(0x0000_ff00)
}

fn fill_on_alpha(under: u32, color: u32, opacity: u32) -> u32 {
    let below = under >> 24;
    let at = (below.wrapping_add(opacity << 8) & 0xffff) as usize;
    let alpha = 255_u32.wrapping_sub((255 - below).wrapping_mul(255_u32.wrapping_sub(opacity)) >> 8);
    toward(under, color, OPACITY.ratio[at].into()) | alpha << 24
}

/// 色を `color` の下へ敷いて、不透明にする。
fn color_mat(a: &mut Arguments) -> Result<u64> {
    let (dest, color, length) = (a.long(), a.long(), count(a));
    update(dest, length, |pixel| {
        toward(color, pixel, pixel >> 24) | 0xff00_0000
    })
}

// 縦の和。

/// 画素の 4 つの成分。`PREMULTIPLIED` なら、色に不透明度を掛ける。
fn parts<const PREMULTIPLIED: bool>(pixel: u32) -> [u32; 4] {
    let [blue, green, red, alpha] = pixel.to_le_bytes().map(u32::from);
    if !PREMULTIPLIED {
        return [blue, green, red, alpha];
    }
    let scale = alpha + (alpha >> 7);
    let [blue, green, red] = [blue, green, red].map(|color| (color * scale) >> 8);
    [blue, green, red, alpha]
}

/// 引数は、和、加える行、引く行、数。`WIDE` なら和は 32 ビット。
fn add_sub_sum<const WIDE: bool, const PREMULTIPLIED: bool>(a: &mut Arguments) -> Result<u64> {
    let (sum, add, sub, length) = (a.long(), a.long(), a.long(), count(a));
    let (add, sub) = (longs(add, length), longs(sub, length));
    let changes = add.into_iter().zip(sub).flat_map(|(add, sub)| {
        let (add, sub) = (parts::<PREMULTIPLIED>(add), parts::<PREMULTIPLIED>(sub));
        std::array::from_fn::<u32, 4, _>(|part| add[part].wrapping_sub(sub[part]))
    });
    if WIDE {
        let sums = longs(sum, length * 4).into_iter().zip(changes);
        write_longs(sum, sums.map(|(sum, change)| sum.wrapping_add(change)))
    } else {
        let sums = words(sum, length * 4).into_iter().zip(changes);
        write_words(sum, sums.map(|(sum, change)| sum.wrapping_add(change as u16)))
    }
}

// ガンマの調整。表は、青、緑、赤の順に 256 バイトずつ。

fn init_gamma(a: &mut Arguments) -> Result<u64> {
    let (table, data) = (a.long(), a.long());
    let data = longs(data, 9);
    let channel = |index: usize| {
        let gamma = f32::from_bits(data[index * 3]);
        let (floor, ceiling) = (data[index * 3 + 1] as i32, data[index * 3 + 2] as i32);
        let range = f64::from(ceiling.wrapping_sub(floor));
        let exponent = 1.0 / f64::from(gamma);
        (0..256).map(move |level| {
            let rate = (f64::from(level) / 255.0).ln();
            let value = (rate * exponent).exp() * range + 0.5 + f64::from(floor);
            (value as i32).clamp(0, 255) as u8
        })
    };
    // 調整の内容は赤、緑、青の順。
    let bytes: Vec<u8> = channel(2).chain(channel(1)).chain(channel(0)).collect();
    write(table, &bytes)
}

fn adjust_gamma<const PREMULTIPLIED: bool>(a: &mut Arguments) -> Result<u64> {
    let (dest, length, table) = (a.long(), count(a), a.long());
    let table = read(table, 768);
    let look = |part: usize, level: u32| u32::from(table[part * 256 + level as usize]);
    update(dest, length, |pixel| {
        let alpha = pixel >> 24;
        if alpha == 0 && (!PREMULTIPLIED || pixel == 0) {
            return pixel;
        }
        let channels = |map: &dyn Fn(usize, u32) -> u32| {
            (0..3).fold(pixel & 0xff00_0000, |result, part| {
                result.wrapping_add(map(part, pixel >> (part * 8) & 0xff) << (part * 8))
            })
        };
        if !PREMULTIPLIED || alpha == 255 {
            return channels(&|part, level| look(part, level));
        }
        let scale = alpha + (alpha >> 7);
        let reciprocal = 0x1_0000_u32.checked_div(alpha).unwrap_or(0x7fff).min(0x7fff);
        channels(&|part, level| {
            if level > alpha {
                ((look(part, 255) * scale) >> 8) + level - alpha
            } else {
                (look(part, (reciprocal * level) >> 8) * scale) >> 8
            }
        })
    })
}

// 並べ替え。

fn swap_lines<const SIZE: usize>(a: &mut Arguments) -> Result<u64> {
    let (first, second, length) = (a.long(), a.long(), count(a));
    let (upper, lower) = (read(first, length * SIZE), read(second, length * SIZE));
    write(first, &lower)?;
    write(second, &upper)
}

fn reverse<const SIZE: usize>(a: &mut Arguments) -> Result<u64> {
    let (pixels, length) = (a.long(), count(a));
    let row = read(pixels, length * SIZE);
    let reversed: Vec<u8> = row
        .as_chunks::<SIZE>()
        .0
        .iter()
        .rev()
        .flatten()
        .copied()
        .collect();
    write(pixels, &reversed)
}

// 減色。

const DITHER: [[u32; 4]; 4] = [[0, 12, 2, 14], [8, 4, 10, 6], [3, 15, 1, 13], [11, 7, 9, 5]];

/// `level` を `0..=steps` の段階にする。端数が `DITHER` の値を超えたら切り上げる。
fn dithered(level: u32, steps: u32, threshold: u32) -> u32 {
    let scaled = f64::from(level) / 255.0 * f64::from(steps);
    let whole = scaled as u32;
    whole + u32::from(f64::from(threshold) / 16.0 < scaled - f64::from(whole))
}

/// 引数は、転送先、転送元、数、画面の位置。16 ビットへ減らす。
fn dither_16<const GREEN_BITS: u32>(a: &mut Arguments) -> Result<u64> {
    let (dest, source, length, x, y) = (a.long(), a.long(), count(a), a.int(), a.int());
    let row = (y & 3) as usize;
    let pixels = longs(source, length)
        .into_iter()
        .enumerate()
        .map(|(index, pixel)| {
            let column = (x as usize).wrapping_add(index) & 3;
            let threshold = DITHER[row][column];
            // 緑が 6 ビットなら、緑だけ別の並びを使う。
            let green_threshold = if GREEN_BITS == 6 {
                DITHER[(row + 1) % 2][(column + 1) % 2]
            } else {
                threshold
            };
            let [blue, green, red, _] = pixel.to_le_bytes().map(u32::from);
            let green = dithered(green, (1 << GREEN_BITS) - 1, green_threshold);
            let color = dithered(red, 31, threshold) << (5 + GREEN_BITS);
            (color + (green << 5) + dithered(blue, 31, threshold)) as u16
        });
    write_words(dest, pixels)
}

/// 252 色のパレットの番号にする。
fn dither_8(a: &mut Arguments) -> Result<u64> {
    let (dest, source, length, x, y) = (a.long(), a.long(), count(a), a.int(), a.int());
    let row = (y & 3) as usize;
    let pixels = longs(source, length)
        .into_iter()
        .enumerate()
        .map(|(index, pixel)| {
            let column = (x as usize).wrapping_add(index) & 3;
            let [blue, green, red, _] = pixel.to_le_bytes().map(u32::from);
            let red = dithered(red, 5, DITHER[(column + 1) % 2][(row + 1) % 2]);
            let green = dithered(green, 6, DITHER[column][(row + 1) % 2]) * 6;
            let blue = dithered(blue, 5, DITHER[column][row]) * 42;
            (red + green + blue) as u8
        });
    let pixels: Vec<u8> = pixels.collect();
    write(dest, &pixels)
}

/// 引数は、転送先とマスク、数。
fn bind_mask(a: &mut Arguments) -> Result<u64> {
    let (main, mask, length) = (a.long(), a.long(), count(a));
    let mask = read(mask, length);
    let pixels = longs(main, length).into_iter().zip(mask);
    write_longs(
        main,
        pixels.map(|(pixel, mask)| pixel & 0x00ff_ffff | u32::from(mask) << 24),
    )
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    (
        "void ::TVPConstColorAlphaBlend(tjs_uint32 *,tjs_int,tjs_uint32,tjs_int)",
        |a| fill(a, fill_opaque),
    ),
    (
        "void ::TVPConstColorAlphaBlend_d(tjs_uint32 *,tjs_int,tjs_uint32,tjs_int)",
        |a| fill(a, fill_on_alpha),
    ),
    (
        "void ::TVPConstColorAlphaBlend_a(tjs_uint32 *,tjs_int,tjs_uint32,tjs_int)",
        |a| {
            fill(a, |under, color, opacity| {
                over_added(under, opacity, scaled_color(color & 0x00ff_ffff, opacity))
            })
        },
    ),
    (
        "void ::TVPRemoveConstOpacity(tjs_uint32 *,tjs_int,tjs_int)",
        |a| {
            let (dest, length, strength) = (a.long(), count(a), a.long());
            let rest = 255_u32.wrapping_sub(strength);
            update(dest, length, |pixel| {
                (pixel & 0x00ff_ffff).wrapping_add((pixel >> 24).wrapping_mul(rest) << 16 & 0xff00_0000)
            })
        },
    ),
    (
        "void ::TVPAlphaColorMat(tjs_uint32 *,const tjs_uint32,tjs_int)",
        color_mat,
    ),
    (
        "void ::TVPConvertAdditiveAlphaToAlpha(tjs_uint32 *,tjs_int)",
        |a| {
            let (dest, length) = (a.long(), count(a));
            update(dest, length, |pixel| {
                let part = |shift: u32| {
                    let at = (pixel >> 24 << 8 | pixel >> shift & 0xff) as usize;
                    u32::from(DIVIDE[at]) << shift
                };
                pixel & 0xff00_0000 | part(16) | part(8) | part(0)
            })
        },
    ),
    (
        "void ::TVPConvertAlphaToAdditiveAlpha(tjs_uint32 *,tjs_int)",
        |a| {
            let (dest, length) = (a.long(), count(a));
            update(dest, length, |pixel| {
                scaled_color(pixel, pixel >> 24) + (pixel & 0xff00_0000)
            })
        },
    ),
    (
        "void ::TVPAddSubVertSum16(tjs_uint16 *,const tjs_uint32 *,const tjs_uint32 *,tjs_int)",
        add_sub_sum::<false, false>,
    ),
    (
        "void ::TVPAddSubVertSum16_d(tjs_uint16 *,const tjs_uint32 *,const tjs_uint32 *,tjs_int)",
        add_sub_sum::<false, true>,
    ),
    (
        "void ::TVPAddSubVertSum32(tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,tjs_int)",
        add_sub_sum::<true, false>,
    ),
    (
        "void ::TVPAddSubVertSum32_d(tjs_uint32 *,const tjs_uint32 *,const tjs_uint32 *,tjs_int)",
        add_sub_sum::<true, true>,
    ),
    (
        "void ::TVPInitGammaAdjustTempData(tTVPGLGammaAdjustTempData *,const tTVPGLGammaAdjustData *)",
        init_gamma,
    ),
    (
        "void ::TVPUninitGammaAdjustTempData(tTVPGLGammaAdjustTempData *)",
        |_| with(|_| Ok(0)),
    ),
    (
        "void ::TVPAdjustGamma(tjs_uint32 *,tjs_int,tTVPGLGammaAdjustTempData *)",
        adjust_gamma::<false>,
    ),
    (
        "void ::TVPAdjustGamma_a(tjs_uint32 *,tjs_int,tTVPGLGammaAdjustTempData *)",
        adjust_gamma::<true>,
    ),
    (
        "void ::TVPSwapLine8(tjs_uint8 *,tjs_uint8 *,tjs_int)",
        swap_lines::<1>,
    ),
    (
        "void ::TVPSwapLine32(tjs_uint32 *,tjs_uint32 *,tjs_int)",
        swap_lines::<4>,
    ),
    ("void ::TVPReverse8(tjs_uint8 *,tjs_int)", reverse::<1>),
    ("void ::TVPReverse32(tjs_uint32 *,tjs_int)", reverse::<4>),
    ("void ::TVPDoGrayScale(tjs_uint32 *,tjs_int)", |a| {
        let (dest, length) = (a.long(), count(a));
        update(dest, length, |pixel| {
            let [blue, green, red, _] = pixel.to_le_bytes().map(u32::from);
            (((blue * 19 + green * 183 + red * 54) >> 8) * 0x01_0101).wrapping_add(pixel & 0xff00_0000)
        })
    }),
    (
        "void ::TVPDither32BitTo16Bit565(tjs_uint16 *,const tjs_uint32 *,tjs_int,tjs_int,tjs_int)",
        dither_16::<6>,
    ),
    (
        "void ::TVPDither32BitTo16Bit555(tjs_uint16 *,const tjs_uint32 *,tjs_int,tjs_int,tjs_int)",
        dither_16::<5>,
    ),
    (
        "void ::TVPDither32BitTo8Bit(tjs_uint8 *,const tjs_uint32 *,tjs_int,tjs_int,tjs_int)",
        dither_8,
    ),
    (
        "void ::TVPBindMaskToMain(tjs_uint32 *,const tjs_uint8 *,tjs_int)",
        bind_mask,
    ),
];
