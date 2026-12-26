//! 画素の計算を、使える CPU ではまとめて行う。結果は、1 画素ずつの計算と完全に同じになる。
//!
//! どの関数も、先頭から処理した数を返す。残りは、呼び出し側が 1 画素ずつ計算する。

#[cfg(target_arch = "x86_64")]
mod avx2;
#[cfg(target_arch = "aarch64")]
mod neon;

#[cfg(target_arch = "x86_64")]
use avx2 as lanes;
#[cfg(target_arch = "aarch64")]
use neon as lanes;

use crate::{Bitmap, tables::OpacityTables};

/// 1 回にまとめて計算する画素数。
#[cfg(target_arch = "x86_64")]
const LANES: usize = 8;
#[cfg(target_arch = "aarch64")]
const LANES: usize = 4;

/// まとめて計算できるか。
#[inline(always)]
pub fn is_available() -> bool {
    #[cfg(target_arch = "x86_64")]
    return is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    return cfg!(target_arch = "aarch64");
}

/// 16.16 の固定小数点で表した、読む位置。
#[derive(Clone, Copy, Default)]
pub struct Walk {
    pub x: i32,
    pub y: i32,
    pub step_x: i32,
    pub step_y: i32,
}

/// 色の混ぜ方。混ぜた色を、転送元の不透明度の割合で重ねる。
#[derive(Clone, Copy, Debug)]
pub enum Light {
    Normal,
    Add,
    Subtract,
    Multiply,
    Screen,
}

macro_rules! with_lanes {
    ($name:ident($($argument:expr),*)) => {{
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        if is_available() {
            // SAFETY: 命令を使えることを確かめた。範囲は、それぞれの呼び出し側が保証する。
            #[allow(unused_unsafe)]
            return unsafe { lanes::$name($($argument),*) };
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        let _ = ($($argument),*);
        0
    }};
}

/// 画像を斜めにたどって、滑らかに拡大や縮小をした色を並べる。
///
/// # Safety
/// `out` のすべての位置で、周りの 4 画素が `source` の中にあること。
pub unsafe fn sample_walk(source: &Bitmap, walk: Walk, out: &mut [u32]) -> usize {
    with_lanes!(sample_walk(source, walk, out))
}

/// 1 つの行を `x` から `step` ずつ (16.16 の固定小数点) たどるときの、読む位置。多くの行で使い回す。
#[derive(Default)]
pub struct RowSteps {
    walk: Walk,
    /// まとめて計算する画素ごとの、先に求めた位置と割合。
    #[cfg(target_arch = "aarch64")]
    groups: Vec<neon::RowGroup>,
}

impl RowSteps {
    pub fn new(x: i32, step: i32, #[allow(unused)] count: usize) -> Self {
        let walk = Walk {
            x,
            step_x: step,
            ..Walk::default()
        };
        Self {
            walk,
            // SAFETY: 64 ビットの ARM なら必ず使える。
            #[cfg(target_arch = "aarch64")]
            groups: unsafe { neon::row_groups(walk, count) },
        }
    }
}

/// 1 つの行をたどって、横にだけ滑らかに補間した色を並べる。
///
/// # Safety
/// `out` のすべての位置で、右隣も含めて `row` の中にあること。
pub unsafe fn sample_row(row: &[u32], steps: &RowSteps, out: &mut [u32]) -> usize {
    with_lanes!(sample_row(row, steps, out))
}

/// 2 つの行を同じ割合 (0 から 256) で混ぜる。
pub fn mix_rows(upper: &[u32], lower: &[u32], ratio: u32, out: &mut [u32]) -> usize {
    assert!(upper.len() == out.len() && lower.len() == out.len());
    with_lanes!(mix_rows(upper, lower, ratio, out))
}

/// Photoshop 互換の方法で重ねる。不透明度には、先に `opacity / 256` を掛ける。
pub fn light(dest: &mut [u32], source: &[u32], light: Light, opacity: Option<u8>, hold_alpha: bool) -> usize {
    with_lanes!(light(dest, source, light, opacity, hold_alpha))
}

/// `(u, v)` の位置 (画素) の、滑らかに求めた色を並べる。外側は端の色が続くものとする。
pub fn sample_points(texture: &Bitmap, u: &[f32], v: &[f32], out: &mut [u32]) -> usize {
    assert!(!texture.pixels().is_empty() && u.len() == out.len() && v.len() == out.len());
    with_lanes!(sample_points(texture, u, v, out))
}

/// すべての画素に、赤、緑、青、不透明度の順の値を掛ける。
pub fn tint_evenly(colors: &mut [u32], ratios: [f32; 4]) -> usize {
    with_lanes!(tint_evenly(colors, ratios))
}

/// 画素ごとに違う値を掛ける。
pub fn tint_all(colors: &mut [u32], ratios: [&[f32]; 4]) -> usize {
    with_lanes!(tint_all(colors, ratios))
}

/// 不透明度を持つ画像に重ねる。不透明度には、先に `opacity / 256` を掛ける。
pub fn over(dest: &mut [u32], source: &[u32], opacity: Option<u32>, tables: &OpacityTables) -> usize {
    with_lanes!(over(dest, source, opacity, tables))
}

#[cfg(all(test, any(target_arch = "x86_64", target_arch = "aarch64")))]
mod tests {
    use super::*;
    use crate::{
        Blend, Method,
        affine::bilinear,
        blend::{blend_row, mix_all, over},
        mesh::sampling::{sample, tint},
        tables::OPACITY,
    };

    fn noise(count: usize, mut seed: u32) -> Vec<u32> {
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        (0..count).map(|_| next()).collect()
    }

    #[test]
    fn walks_like_one_by_one() {
        if !is_available() {
            return;
        }
        let source = Bitmap::from_pixels(61, 40, noise(61 * 40, 7));
        let limit = source.bounds();
        for (step_x, step_y) in [
            (0x8000, 0),
            (0x1_0000, 0),
            (0xa123, 0),
            (0x1_7123, 0),
            (0x9123, 0x4567),
            (0x5000, -0x3000),
        ] {
            let y = if step_y < 0 { 30 << 16 } else { 0x3_4567 };
            let walk = Walk {
                x: 0x1_2345,
                y,
                step_x,
                step_y,
            };
            let is_inside = |index: &i32| {
                let (x, y) = ((walk.x + step_x * index) >> 16, (walk.y + step_y * index) >> 16);
                x + 1 < 61 && y >= 0 && y + 1 < 40
            };
            let count = (0..200).take_while(is_inside).count();
            let mut out = vec![0; count];
            // SAFETY: `count` は周りの画素が内側にある数。
            let done = unsafe { sample_walk(&source, walk, &mut out) };
            assert!(done > 0 && count - done < LANES);
            for (index, color) in out[..done].iter().enumerate() {
                let index = index as i32;
                let expected = bilinear(
                    &source,
                    &limit,
                    (walk.x + step_x * index).into(),
                    (walk.y + step_y * index).into(),
                );
                assert_eq!(*color, expected, "{step_x:x} {step_y:x} {index}");
            }
        }
    }

    #[test]
    fn samples_rows_like_one_by_one() {
        if !is_available() {
            return;
        }
        let rows = [23, 29].map(|seed| noise(61, seed));
        for step in [0x8000, 0x1_0000, 0xa123, 0x1_7123, -0x9123] {
            let x = if step < 0 { 59 << 16 } else { 0x1_2345 };
            let is_inside = |index: &i32| (0..60).contains(&((x + step * index) >> 16));
            let count = (0..200).take_while(is_inside).count();
            let steps = RowSteps::new(x, step, count);
            for row in &rows {
                let mut out = vec![0; count];
                // SAFETY: `count` は右隣の画素が内側にある数。
                let done = unsafe { sample_row(row, &steps, &mut out) };
                assert!(done > 0 && count - done < LANES);
                for (index, color) in out[..done].iter().enumerate() {
                    let x = x + step * index as i32;
                    let (left, ratio) = ((x >> 16) as usize, (x & 0xffff) as u32 >> 8);
                    let expected = mix_all(row[left], row[left + 1], ratio + (ratio >> 7));
                    assert_eq!(*color, expected, "{step:x} {index}");
                }
            }
        }
        for ratio in [0, 1, 77, 255, 256] {
            let mut out = vec![0; 61];
            let done = mix_rows(&rows[0], &rows[1], ratio, &mut out);
            assert!(61 - done < LANES);
            for index in 0..done {
                assert_eq!(out[index], mix_all(rows[0][index], rows[1][index], ratio));
            }
        }
    }

    #[test]
    fn lights_like_one_by_one() {
        if !is_available() {
            return;
        }
        // すべての色の組を含める。
        let pairs = |shift: u32| -> Vec<u32> {
            (0..0x1_0000_u32)
                .map(|pair| (pair >> shift & 0xff) * 0x01_0101)
                .collect()
        };
        let alphas = noise(0x1_0000, 41);
        for (kind, method) in [
            (Light::Normal, Method::PsNormal),
            (Light::Add, Method::PsAdditive),
            (Light::Subtract, Method::PsSubtractive),
            (Light::Multiply, Method::PsMultiplicative),
            (Light::Screen, Method::PsScreen),
        ] {
            for (opacity, hold_alpha) in [(255, false), (255, true), (192, false), (1, true)] {
                for solid in [0, 0xff00_0000] {
                    let source: Vec<u32> = pairs(0)
                        .iter()
                        .zip(&alphas)
                        .map(|(color, alpha)| color | alpha & 0xff00_0000 | solid)
                        .collect();
                    let dest: Vec<u32> = pairs(8)
                        .iter()
                        .zip(&alphas)
                        .map(|(color, alpha)| color | alpha << 24)
                        .collect();
                    let mut out = dest.clone();
                    let scaled = (opacity != 255).then_some(opacity as u8);
                    assert_eq!(light(&mut out, &source, kind, scaled, hold_alpha), 0x1_0000);
                    for ((out, dest), source) in out.iter().zip(dest).zip(source) {
                        let mut expected = [dest];
                        // 1 画素だけなら、まとめて計算されない。
                        blend_row(&mut expected, &[source], Blend::new(method, opacity, hold_alpha));
                        assert_eq!(*out, expected[0], "{kind:?} {dest:x} {source:x}");
                    }
                }
            }
        }
    }

    #[test]
    fn samples_points_like_one_by_one() {
        if !is_available() {
            return;
        }
        // 端より外側や、1 画素だけの画像も読める。
        for (width, height) in [(61, 40), (1, 1), (2, 3)] {
            let texture = Bitmap::from_pixels(width, height, noise((width * height) as usize, 11));
            for count in [3, 8, 200] {
                let place = |seed: u32, size: i32| -> Vec<f32> {
                    noise(count, seed)
                        .iter()
                        .map(|value| *value as f32 / u32::MAX as f32 * (size + 6) as f32 - 3.0)
                        .collect()
                };
                let (u, v) = (place(13, width), place(17, height));
                let mut out = vec![0; count];
                let done = sample_points(&texture, &u, &v, &mut out);
                assert!(count - done < LANES);
                let expected: Vec<_> = u.iter().zip(&v).map(|(u, v)| sample(&texture, *u, *v)).collect();
                assert_eq!(out[..done], expected[..done]);
            }
        }
    }

    #[test]
    fn tints_like_one_by_one() {
        if !is_available() {
            return;
        }
        let colors = noise(4096, 19);
        let ratios = [23, 29, 31, 37].map(|seed| -> Vec<f32> {
            noise(4096, seed)
                .iter()
                .map(|value| *value as f32 / u32::MAX as f32 * 2.2 - 0.1)
                .collect()
        });
        let at = |index: usize| ratios.each_ref().map(|values| values[index]);
        let mut out = colors.clone();
        assert_eq!(
            tint_all(&mut out, ratios.each_ref().map(|values| &values[..])),
            4096
        );
        assert!(
            out.iter()
                .zip(&colors)
                .enumerate()
                .all(|(index, (out, color))| *out == tint(*color, at(index)))
        );
        for index in 0..20 {
            let mut out = colors.clone();
            assert_eq!(tint_evenly(&mut out, at(index)), 4096);
            assert!(
                out.iter()
                    .zip(&colors)
                    .all(|(out, color)| *out == tint(*color, at(index)))
            );
        }
    }

    #[test]
    fn overlays_like_one_by_one() {
        if !is_available() {
            return;
        }
        let tables = &*OPACITY;
        for (mask, opacity) in [
            (u32::MAX, None),
            (u32::MAX, Some(192)),
            (0x00ff_ffff, None),
            (0x01ff_ffff, Some(3)),
            (0, None),
        ] {
            for dest_mask in [u32::MAX, 0x00ff_ffff, 0] {
                for solid in [0, 0xff00_0000] {
                    let source: Vec<u32> = noise(4096, 3).iter().map(|color| color & mask | solid).collect();
                    let dest: Vec<u32> = noise(4096, 5).iter().map(|color| color & dest_mask).collect();
                    let mut out = dest.clone();
                    assert_eq!(super::over(&mut out, &source, opacity, tables), 4096);
                    for ((out, dest), source) in out.iter().zip(dest).zip(source) {
                        let alpha = opacity.map_or(source >> 24, |opacity| ((source >> 24) * opacity) >> 8);
                        assert_eq!(
                            *out,
                            over(dest, source, alpha, &tables.ratio, &tables.result),
                            "{dest:x} {source:x}"
                        );
                    }
                }
            }
        }
    }
}
