//! 画素の合成。

use crate::{
    Bitmap, Rect,
    simd::{self, Light},
    tables::{COLOR_BURN, COLOR_DODGE, OPACITY, RECIPROCAL, SOFT_LIGHT},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Copy,
    CopyOnAlpha,
    CopyOnAddAlpha,
    Alpha,
    AlphaOnAlpha,
    AlphaOnAddAlpha,
    AddAlpha,
    AddAlphaOnAlpha,
    AddAlphaOnAddAlpha,
    Add,
    Subtract,
    Multiply,
    Dodge,
    Darken,
    Lighten,
    Screen,
    PsNormal,
    PsAdditive,
    PsSubtractive,
    PsMultiplicative,
    PsScreen,
    PsOverlay,
    PsHardLight,
    PsSoftLight,
    PsColorDodge,
    PsColorDodge5,
    PsColorBurn,
    PsLighten,
    PsDarken,
    PsDifference,
    PsDifference5,
    PsExclusion,
}

/// 合成の方法、不透明度、転送先の不透明度を変えずに残すかどうか。
#[derive(Clone, Copy, Debug)]
pub struct Blend {
    pub method: Method,
    pub opacity: i32,
    pub hold_alpha: bool,
}

impl Blend {
    pub const COPY: Self = Self::new(Method::Copy, 255, false);

    /// 転送先を、転送元で置き換えるだけ。
    pub fn is_plain_copy(&self) -> bool {
        self.method == Method::Copy && self.opacity == 255 && !self.hold_alpha
    }

    pub const fn new(method: Method, opacity: i32, hold_alpha: bool) -> Self {
        Self {
            method,
            opacity,
            hold_alpha,
        }
    }
}

const MAIN: u32 = 0x00ff_ffff;
const ALPHA: u32 = 0xff00_0000;
const RED_BLUE: u32 = 0x00ff_00ff;
const GREEN: u32 = 0x0000_ff00;

/// 各成分に `factor / 256` を掛ける。不透明度の成分は 0 になる。
#[inline(always)]
fn scale(color: u32, factor: u32) -> u32 {
    ((((color & GREEN) * factor) >> 8) & GREEN) + ((((color & RED_BLUE) * factor) >> 8) & RED_BLUE)
}

/// 不透明度も含めた 4 成分に `factor / 256` を掛ける。
#[inline(always)]
fn scale_all(color: u32, factor: u32) -> u32 {
    ((((color & RED_BLUE) * factor) >> 8) & RED_BLUE) + ((((color >> 8) & RED_BLUE) * factor) & !RED_BLUE)
}

#[inline(always)]
pub(crate) fn mix(dest: u32, source: u32, ratio: u32) -> u32 {
    let red_blue = dest & RED_BLUE;
    let red_blue =
        red_blue.wrapping_add((source & RED_BLUE).wrapping_sub(red_blue).wrapping_mul(ratio) >> 8) & RED_BLUE;
    let green = dest & GREEN;
    let green = green.wrapping_add((source & GREEN).wrapping_sub(green).wrapping_mul(ratio) >> 8) & GREEN;
    red_blue | green
}

/// 不透明度も含めた 4 成分を混ぜる。
#[inline(always)]
pub fn mix_all(dest: u32, source: u32, ratio: u32) -> u32 {
    let low = dest & RED_BLUE;
    let low = low.wrapping_add((source & RED_BLUE).wrapping_sub(low).wrapping_mul(ratio) >> 8) & RED_BLUE;
    let high = (dest >> 8) & RED_BLUE;
    let high =
        high.wrapping_add(((source >> 8) & RED_BLUE).wrapping_sub(high).wrapping_mul(ratio) >> 8) & RED_BLUE;
    low | high << 8
}

/// 各成分ごとに `f` を適用する。
#[inline(always)]
fn each_byte(dest: u32, source: u32, f: impl Fn(u32, u32) -> u32) -> u32 {
    let mut result = 0;
    for shift in [0, 8, 16, 24] {
        result |= f(dest >> shift & 0xff, source >> shift & 0xff) << shift;
    }
    result
}

/// 色の 3 成分だけに `f` を適用する。
#[inline(always)]
fn each_color(dest: u32, source: u32, f: impl Fn(u32, u32) -> u32) -> u32 {
    let mut result = 0;
    for shift in [0, 8, 16] {
        result |= f(dest >> shift & 0xff, source >> shift & 0xff) << shift;
    }
    result
}

#[inline(always)]
fn saturating_add(a: u32, b: u32) -> u32 {
    let overflow = ((a & b) + (((a ^ b) >> 1) & 0x7f7f_7f7f)) & 0x8080_8080;
    let overflow = (overflow << 1).wrapping_sub(overflow >> 7);
    a.wrapping_add(b).wrapping_sub(overflow) | overflow
}

#[inline(always)]
fn subtract(dest: u32, source: u32) -> u32 {
    let mask = ((source & dest) + (((source ^ dest) >> 1) & 0x7f7f_7f7f)) & 0x8080_8080;
    let mask = (mask << 1).wrapping_sub(mask >> 7);
    source.wrapping_add(dest).wrapping_sub(mask) & mask
}

#[inline(always)]
fn multiply(dest: u32, source: u32) -> u32 {
    each_color(dest, source, |dest, source| (dest * source) >> 8)
}

#[inline(always)]
fn dodge(dest: u32, source: u32, reciprocal: &[u32; 256]) -> u32 {
    each_color(dest, source, |dest, source| {
        ((dest * reciprocal[255 - source as usize]) >> 8).min(255)
    })
}

/// 不透明度を掛けた画像を重ねる。
#[inline(always)]
pub(crate) fn add_alpha_on_add_alpha(dest: u32, source: u32) -> u32 {
    let source_alpha = source >> 24;
    let dest_alpha = dest >> 24;
    let alpha = dest_alpha + source_alpha - ((dest_alpha * source_alpha) >> 8);
    let alpha = alpha - (alpha >> 8);
    (alpha << 24) + saturating_add(scale(dest, source_alpha ^ 0xff), source & MAIN)
}

/// 色に不透明度を掛ける。
#[inline(always)]
pub(crate) fn premultiply(color: u32) -> u32 {
    scale(color, color >> 24) | (color & ALPHA)
}

#[inline(always)]
fn add_alpha(dest: u32, source: u32) -> u32 {
    saturating_add(scale(dest, !source >> 24), source)
}

#[inline(always)]
fn ps_overlay(base: u32, top: u32) -> u32 {
    if base < 128 {
        // `>> 7` による誤差が、明るい側とつながるように補う。
        ((base * (top | 1)) >> 7).min(255)
    } else {
        (((top & 0xfe) + base) * 2 - 255)
            .saturating_sub((base * (top | 1)) >> 7)
            .min(255)
    }
}

/// Photoshop 互換の合成。`light` でまとめて計算し、残りの画素に `f` を適用する。
#[inline(always)]
fn light_row(dest: &mut [u32], source: &[u32], blend: Blend, light: Light, f: impl Fn(u32, u32, u32) -> u32) {
    let done = match u8::try_from(blend.opacity) {
        Ok(255) => simd::light(dest, source, light, None, blend.hold_alpha),
        Ok(opacity) => simd::light(dest, source, light, Some(opacity), blend.hold_alpha),
        Err(_) => 0,
    };
    ps_row(&mut dest[done..], &source[done..], blend, f);
}

/// `f(dest, source, alpha)` を、Photoshop 互換の合成として並びに適用する。
#[inline(always)]
fn ps_row(dest: &mut [u32], source: &[u32], blend: Blend, f: impl Fn(u32, u32, u32) -> u32) {
    let opacity = blend.opacity as u32;
    match (blend.opacity == 255, blend.hold_alpha) {
        (true, false) => apply(dest, source, |dest, source| f(dest, source, source >> 24)),
        (true, true) => apply(dest, source, |dest, source| {
            f(dest, source, source >> 24) & MAIN | dest & ALPHA
        }),
        (false, false) => apply(dest, source, |dest, source| {
            f(dest, source, ((source >> 24) * opacity) >> 8)
        }),
        (false, true) => apply(dest, source, |dest, source| {
            f(dest, source, ((source >> 24) * opacity) >> 8) & MAIN | dest & ALPHA
        }),
    }
}

/// 転送元の不透明度を使わない合成。`with_opacity` は不透明度が 255 でないときに使う。
#[inline(always)]
fn plain_row(
    dest: &mut [u32],
    source: &[u32],
    blend: Blend,
    full: impl Fn(u32, u32) -> u32,
    with_opacity: impl Fn(u32, u32, u32) -> u32,
) {
    let opacity = blend.opacity as u32;
    match (blend.opacity == 255, blend.hold_alpha) {
        (true, false) => apply(dest, source, full),
        (true, true) => apply(dest, source, |dest, source| {
            full(dest, source) & MAIN | dest & ALPHA
        }),
        (false, false) => apply(dest, source, |dest, source| with_opacity(dest, source, opacity)),
        (false, true) => apply(dest, source, |dest, source| {
            with_opacity(dest, source, opacity) & MAIN | dest & ALPHA
        }),
    }
}

#[inline(always)]
fn apply(dest: &mut [u32], source: &[u32], f: impl Fn(u32, u32) -> u32) {
    for (dest, source) in dest.iter_mut().zip(source) {
        *dest = f(*dest, *source);
    }
}

/// 透明度を持つ画像に、不透明度 `alpha` の色を重ねる。
#[inline(always)]
pub(crate) fn over(dest: u32, source: u32, alpha: u32, ratio: &[u8; 0x10000], result: &[u8; 0x10000]) -> u32 {
    let index = (alpha << 8 | dest >> 24) as usize & 0xffff;
    mix(dest, source, u32::from(ratio[index])) | u32::from(result[index]) << 24
}

/// 透明度を持つ画像に、透明度を持つ 1 行を重ねる。
#[inline(always)]
fn over_row(dest: &mut [u32], source: &[u32], opacity: Option<u32>) {
    let tables = &*OPACITY;
    let done = simd::over(dest, source, opacity, tables);
    let (dest, source) = (&mut dest[done..], &source[done..]);
    let (ratio, result) = (&*tables.ratio, &*tables.result);
    apply(dest, source, |dest, source| {
        let alpha = opacity.map_or(source >> 24, |opacity| ((source >> 24) * opacity) >> 8);
        over(dest, source, alpha, ratio, result)
    });
}

/// 1 行分を合成する。
pub fn blend_row(dest: &mut [u32], source: &[u32], blend: Blend) {
    #[cfg(target_arch = "x86_64")]
    {
        /// 同じ計算を、コンパイラーに AVX2 の命令へ直させる。
        #[target_feature(enable = "avx2")]
        fn with_avx2(dest: &mut [u32], source: &[u32], blend: Blend) {
            blend_pixels(dest, source, blend);
        }
        if simd::is_available() {
            // SAFETY: AVX2 を使える。
            return unsafe { with_avx2(dest, source, blend) };
        }
    }
    blend_pixels(dest, source, blend);
}

#[inline(always)]
fn blend_pixels(dest: &mut [u32], source: &[u32], blend: Blend) {
    let opacity = blend.opacity as u32;
    let is_full = blend.opacity == 255;
    let scale_inverted = |source: u32, alpha: u32| !scale(!source, alpha);
    match blend.method {
        Method::Copy => match (is_full, blend.hold_alpha) {
            (true, false) => dest.copy_from_slice(source),
            (true, true) => apply(dest, source, |dest, source| dest & ALPHA | source & MAIN),
            (false, false) => apply(dest, source, |dest, source| mix(dest, source, opacity)),
            (false, true) => apply(dest, source, |dest, source| {
                mix(dest, source, opacity) | dest & ALPHA
            }),
        },
        Method::CopyOnAlpha | Method::CopyOnAddAlpha if is_full => {
            apply(dest, source, |_, source| source | ALPHA);
        }
        Method::CopyOnAlpha => {
            let tables = &*OPACITY;
            apply(dest, source, |dest, source| {
                over(dest, source, opacity, &tables.ratio, &tables.result)
            });
        }
        Method::CopyOnAddAlpha => {
            apply(dest, source, |dest, source| {
                add_alpha_on_add_alpha(dest, source & MAIN | opacity << 24)
            });
        }
        Method::Alpha | Method::PsNormal => light_row(dest, source, blend, Light::Normal, mix),
        Method::AlphaOnAlpha => over_row(dest, source, (!is_full).then_some(opacity)),
        Method::AlphaOnAddAlpha => {
            if is_full {
                apply(dest, source, |dest, source| {
                    add_alpha_on_add_alpha(dest, premultiply(source))
                });
            } else {
                apply(dest, source, |dest, source| {
                    let source = source & MAIN | (((source >> 24) * opacity) >> 8) << 24;
                    add_alpha_on_add_alpha(dest, premultiply(source))
                });
            }
        }
        Method::AddAlpha => plain_row(dest, source, blend, add_alpha, |dest, source, opacity| {
            add_alpha(dest, scale_all(source, opacity))
        }),
        // 原作でも実装されていない。
        Method::AddAlphaOnAlpha => {}
        Method::AddAlphaOnAddAlpha => {
            if is_full {
                apply(dest, source, add_alpha_on_add_alpha);
            } else {
                apply(dest, source, |dest, source| {
                    add_alpha_on_add_alpha(dest, scale_all(source, opacity))
                });
            }
        }
        Method::Add => plain_row(dest, source, blend, saturating_add, |dest, source, opacity| {
            saturating_add(dest, scale(source, opacity))
        }),
        Method::Subtract => plain_row(dest, source, blend, subtract, |dest, source, opacity| {
            subtract(dest, scale_inverted(source, opacity))
        }),
        Method::Multiply => plain_row(dest, source, blend, multiply, |dest, source, opacity| {
            multiply(dest, scale_inverted(source, opacity))
        }),
        Method::Dodge => {
            let reciprocal = &*RECIPROCAL;
            plain_row(
                dest,
                source,
                blend,
                |dest, source| dodge(dest, source, reciprocal),
                |dest, source, opacity| dodge(dest, scale(source, opacity), reciprocal),
            );
        }
        Method::Darken => {
            let darken = |dest, source| each_byte(dest, source, |dest, source| dest.min(source));
            plain_row(dest, source, blend, darken, |dest, source, opacity| {
                mix(dest, darken(dest, source), opacity)
            });
        }
        Method::Lighten => {
            let lighten = |dest, source| each_byte(dest, source, |dest, source| dest.max(source));
            plain_row(dest, source, blend, lighten, |dest, source, opacity| {
                mix(dest, lighten(dest, source), opacity)
            });
        }
        Method::Screen => plain_row(
            dest,
            source,
            blend,
            |dest, source| !multiply(!dest, !source),
            |dest, source, opacity| !multiply(!dest, !scale(source, opacity)),
        ),
        Method::PsAdditive => light_row(dest, source, blend, Light::Add, |dest, source, alpha| {
            mix(
                dest,
                each_color(dest, source, |dest, source| (dest + source).min(255)),
                alpha,
            )
        }),
        Method::PsSubtractive => light_row(dest, source, blend, Light::Subtract, |dest, source, alpha| {
            let color = each_color(dest, source, |dest, source| dest.saturating_sub(255 - source));
            mix(dest, color, alpha)
        }),
        Method::PsMultiplicative => {
            light_row(dest, source, blend, Light::Multiply, |dest, source, alpha| {
                mix(dest, multiply(dest, source), alpha)
            });
        }
        Method::PsScreen => light_row(dest, source, blend, Light::Screen, |dest, source, alpha| {
            let gain = each_color(dest, source, |dest, source| source - ((dest * source) >> 8));
            (dest & MAIN) + scale(gain, alpha)
        }),
        Method::PsOverlay => ps_row(dest, source, blend, |dest, source, alpha| {
            mix(dest, each_color(dest, source, ps_overlay), alpha)
        }),
        Method::PsHardLight => ps_row(dest, source, blend, |dest, source, alpha| {
            mix(dest, each_color(source, dest, ps_overlay), alpha)
        }),
        Method::PsSoftLight => ps_table(dest, source, blend, &SOFT_LIGHT),
        Method::PsColorDodge => ps_table(dest, source, blend, &COLOR_DODGE),
        Method::PsColorBurn => ps_table(dest, source, blend, &COLOR_BURN),
        Method::PsColorDodge5 => {
            let table = &**COLOR_DODGE;
            ps_row(dest, source, blend, |dest, source, alpha| {
                look_up(dest, scale(source, alpha), table)
            });
        }
        Method::PsLighten => ps_row(dest, source, blend, |dest, source, alpha| {
            mix(dest, each_color(dest, source, u32::max), alpha)
        }),
        Method::PsDarken => ps_row(dest, source, blend, |dest, source, alpha| {
            mix(dest, each_color(dest, source, u32::min), alpha)
        }),
        Method::PsDifference => ps_row(dest, source, blend, |dest, source, alpha| {
            mix(dest, each_color(dest, source, u32::abs_diff), alpha)
        }),
        Method::PsDifference5 => ps_row(dest, source, blend, |dest, source, alpha| {
            each_color(dest, scale(source, alpha), u32::abs_diff)
        }),
        Method::PsExclusion => ps_row(dest, source, blend, |dest, source, alpha| {
            each_color(dest, source, |dest, source| {
                let gain = source as i32 - ((dest * source) >> 7) as i32;
                (dest as i32 + ((gain * alpha as i32) >> 8)) as u32 & 0xff
            })
        }),
    }
}

#[inline(always)]
fn look_up(dest: u32, source: u32, table: &[u8; 0x10000]) -> u32 {
    each_color(dest, source, |dest, source| {
        u32::from(table[(source << 8 | dest) as usize])
    })
}

fn ps_table(dest: &mut [u32], source: &[u32], blend: Blend, table: &[u8; 0x10000]) {
    ps_row(dest, source, blend, |dest, source, alpha| {
        mix(dest, look_up(dest, source, table), alpha)
    });
}

impl Bitmap {
    /// `source` の `source_area` を、左上が `(x, y)` に来るように重ねる。
    pub fn draw(&mut self, x: i32, y: i32, source: &Bitmap, source_area: Rect, blend: Blend) {
        if blend.is_plain_copy() {
            self.copy(x, y, source, source_area);
        } else if blend.opacity != 0 {
            self.combine(x, y, source, source_area, |dest, source| {
                blend_row(dest, source, blend)
            });
        }
    }

    /// 不透明度だけを写す。
    pub fn copy_alpha(&mut self, x: i32, y: i32, source: &Bitmap, source_area: Rect) {
        self.combine(x, y, source, source_area, |dest, source| {
            apply(dest, source, |dest, source| dest & MAIN | source & ALPHA);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(dest: u32, source: u32, method: Method, opacity: i32, hold_alpha: bool) -> u32 {
        let mut row = [dest];
        blend_row(&mut row, &[source], Blend::new(method, opacity, hold_alpha));
        row[0]
    }

    #[test]
    fn transparent_source_keeps_the_destination() {
        assert_eq!(
            one(0x80ab_cdef, 0x0012_3456, Method::AlphaOnAlpha, 255, false),
            0x80ab_cdef
        );
        assert_eq!(
            one(0x8020_3040, 0x0000_0000, Method::AddAlphaOnAddAlpha, 255, false),
            0x801f_2f3f
        );
    }

    #[test]
    fn opaque_source_replaces_the_destination() {
        // 原作と同じく、割合 255 を 256 で割るので 1 だけ暗くなる。
        assert_eq!(
            one(0x0000_0000, 0xff12_3456, Method::AlphaOnAlpha, 255, false),
            0xff11_3355
        );
        assert_eq!(
            one(0x4000_0000, 0x0012_3456, Method::CopyOnAlpha, 255, false),
            0xff12_3456
        );
        assert_eq!(
            one(0x40ff_ffff, 0x0012_3456, Method::Copy, 255, true),
            0x4012_3456
        );
    }

    #[test]
    fn saturates() {
        assert_eq!(one(0xff80_80ff, 0x0080_7f01, Method::Add, 255, true), 0xffff_ffff);
        assert_eq!(
            one(0xff10_80ff, 0x0000_ffff, Method::Subtract, 255, true),
            0xff00_80ff
        );
    }

    #[test]
    fn overlay_does_not_overflow() {
        for base in 0..=255 {
            for top in 0..=255 {
                assert!(
                    ps_overlay(base, top) <= 255,
                    "{base} {top} {}",
                    ps_overlay(base, top)
                );
            }
        }
    }
}
