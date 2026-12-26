//! NEON での計算。64 ビットの ARM なら必ず使える。

use std::arch::aarch64::*;

use super::{LANES, Light, RowSteps, Walk};
use crate::{Bitmap, tables::OpacityTables};

/// `a + (b - a) * ratio / 256`。各成分は 16 ビットで、`ratio` は 0 から 256。
/// 途中の値は 16 ビットを超えて折り返すが、和は必ず収まる。
#[target_feature(enable = "neon")]
#[inline]
fn lerp(a: uint16x8_t, b: uint16x8_t, ratio: uint16x8_t) -> uint16x8_t {
    vshrq_n_u16::<8>(vmlaq_u16(vshlq_n_u16::<8>(a), vsubq_u16(b, a), ratio))
}

/// 4 画素を、16 ビットの成分 4 つずつに広げたもの。
#[derive(Clone, Copy)]
struct Wide(uint16x8_t, uint16x8_t);

impl Wide {
    #[target_feature(enable = "neon")]
    #[inline]
    fn colors(colors: uint32x4_t) -> Self {
        let bytes = vreinterpretq_u8_u32(colors);
        Self(vmovl_u8(vget_low_u8(bytes)), vmovl_high_u8(bytes))
    }

    /// 画素ごとの割合を、4 つの成分すべてに置く。
    #[target_feature(enable = "neon")]
    #[inline]
    fn ratios(ratios: uint32x4_t) -> Self {
        let both = vsliq_n_u32::<16>(ratios, ratios);
        Self(
            vreinterpretq_u16_u32(vzip1q_u32(both, both)),
            vreinterpretq_u16_u32(vzip2q_u32(both, both)),
        )
    }

    #[target_feature(enable = "neon")]
    #[inline]
    fn mix(self, other: Self, ratio: Self) -> Self {
        Self(lerp(self.0, other.0, ratio.0), lerp(self.1, other.1, ratio.1))
    }

    #[target_feature(enable = "neon")]
    #[inline]
    fn narrow(self) -> uint32x4_t {
        vreinterpretq_u32_u8(vmovn_high_u16(vmovn_u16(self.0), self.1))
    }
}

/// 左上、右上、左下、右下の順の 4 画素。
type Corners = [uint32x4_t; 4];

#[target_feature(enable = "neon")]
#[inline]
fn bilinear(
    [upper_left, upper_right, lower_left, lower_right]: Corners,
    ratio_x: Wide,
    ratio_y: Wide,
) -> uint32x4_t {
    let upper = Wide::colors(upper_left).mix(Wide::colors(upper_right), ratio_x);
    let lower = Wide::colors(lower_left).mix(Wide::colors(lower_right), ratio_x);
    upper.mix(lower, ratio_y).narrow()
}

/// 16.16 の固定小数点の端数を、0 から 256 の割合にする。
#[target_feature(enable = "neon")]
#[inline]
fn fixed_ratio(value: int32x4_t) -> uint32x4_t {
    let ratio = vandq_u32(vshrq_n_u32::<8>(vreinterpretq_u32_s32(value)), vdupq_n_u32(0xff));
    vsraq_n_u32::<7>(ratio, ratio)
}

#[target_feature(enable = "neon")]
#[inline]
fn each(value: int32x4_t) -> [usize; LANES] {
    let mut each = [0; LANES];
    // SAFETY: 4 つ分の場所がある。
    unsafe { vst1q_s32(each.as_mut_ptr(), value) };
    each.map(|value| value as usize)
}

/// `index` の画素と、その右隣の画素。
///
/// # Safety
/// `index` は負でなく、右隣も含めて `pixels` の中にあること。
#[target_feature(enable = "neon")]
#[inline]
unsafe fn gather_pairs(pixels: *const u32, index: int32x4_t) -> (uint32x4_t, uint32x4_t) {
    // SAFETY: 呼び出し側が範囲を保証する。
    let [a, b, c, d] = each(index).map(|index| unsafe { vld1_u32(pixels.add(index)) });
    let (first, second) = (vcombine_u32(a, b), vcombine_u32(c, d));
    (vuzp1q_u32(first, second), vuzp2q_u32(first, second))
}

impl Walk {
    #[target_feature(enable = "neon")]
    #[inline]
    fn at(self, index: usize) -> (int32x4_t, int32x4_t) {
        // SAFETY: 4 つ分の値がある。
        let counting = unsafe { vld1q_s32([0, 1, 2, 3].as_ptr()) };
        let along = |start: i32, step: i32| {
            // 最後の画素より先の位置は使わないので、折り返してもよい。
            let start = start.wrapping_add(step.wrapping_mul(index as i32));
            vmlaq_n_s32(vdupq_n_s32(start), counting, step)
        };
        (along(self.x, self.step_x), along(self.y, self.step_y))
    }
}

/// 画像を斜めにたどって、滑らかに拡大や縮小をした色を並べる。書いた数を返す。残りは 4 未満。
///
/// # Safety
/// `out` のすべての位置で、周りの 4 画素が `source` の中にあること。
#[target_feature(enable = "neon")]
pub unsafe fn sample_walk(source: &Bitmap, walk: Walk, out: &mut [u32]) -> usize {
    let (pixels, width) = (source.pixels().as_ptr(), source.width());
    let outs = out.as_chunks_mut::<LANES>().0;
    for (index, out) in outs.iter_mut().enumerate() {
        let (x, y) = walk.at(index * LANES);
        let index = vmlaq_n_s32(vshrq_n_s32::<16>(x), vshrq_n_s32::<16>(y), width);
        // SAFETY: 呼び出し側が範囲を保証する。
        let (upper, lower) = unsafe {
            (
                gather_pairs(pixels, index),
                gather_pairs(pixels.add(width as usize), index),
            )
        };
        let colors = bilinear(
            [upper.0, upper.1, lower.0, lower.1],
            Wide::ratios(fixed_ratio(x)),
            Wide::ratios(fixed_ratio(y)),
        );
        // SAFETY: 4 つ分の場所がある。
        unsafe { vst1q_u32(out.as_mut_ptr(), colors) };
    }
    outs.len() * LANES
}

/// 続く 4 画素の、行の中での位置と、右隣を混ぜる割合。
pub struct RowGroup {
    /// 最初の画素の番号。
    first: u32,
    /// `first` から読んだ 4 画素の中での、バイトの番号。
    bytes: uint8x16_t,
    ratios: Wide,
}

/// 元の画素を飛ばさずに進むなら、4 画素分が連続した 5 画素に収まるので、位置を先に求める。
#[target_feature(enable = "neon")]
pub fn row_groups(walk: Walk, count: usize) -> Vec<RowGroup> {
    if !(0..=0x1_0000).contains(&walk.step_x) {
        return Vec::new();
    }
    let mut groups = Vec::with_capacity(count / LANES);
    for index in 0..count / LANES {
        let x = walk.at(index * LANES).0;
        let column = vshrq_n_s32::<16>(x);
        let offset = vreinterpretq_u32_s32(vsubq_s32(column, vdupq_laneq_s32::<0>(column)));
        groups.push(RowGroup {
            first: vgetq_lane_s32::<0>(column) as u32,
            bytes: vreinterpretq_u8_u32(vmlaq_n_u32(vdupq_n_u32(0x0302_0100), offset, 0x0404_0404)),
            ratios: Wide::ratios(fixed_ratio(x)),
        });
    }
    groups
}

/// 1 つの行をたどって、横にだけ滑らかに補間した色を並べる。書いた数を返す。残りは 4 未満。
///
/// # Safety
/// `out` のすべての位置で、右隣も含めて `row` の中にあること。
#[target_feature(enable = "neon")]
pub unsafe fn sample_row(row: &[u32], steps: &RowSteps, out: &mut [u32]) -> usize {
    let pixels = row.as_ptr();
    let outs = out.as_chunks_mut::<LANES>().0;
    let mut done = 0;
    for (group, out) in steps.groups.iter().zip(&mut *outs) {
        let first = group.first as usize;
        if first + LANES >= row.len() {
            break;
        }
        // SAFETY: 読む 5 画素は `row` の中にある。
        let load = |index: usize| unsafe {
            let colors = vreinterpretq_u8_u32(vld1q_u32(pixels.add(index)));
            vreinterpretq_u32_u8(vqtbl1q_u8(colors, group.bytes))
        };
        let colors = Wide::colors(load(first))
            .mix(Wide::colors(load(first + 1)), group.ratios)
            .narrow();
        // SAFETY: 4 つ分の場所がある。
        unsafe { vst1q_u32(out.as_mut_ptr(), colors) };
        done += 1;
    }
    for (index, out) in outs.iter_mut().enumerate().skip(done) {
        let x = steps.walk.at(index * LANES).0;
        // SAFETY: 範囲は呼び出し側が保証し、`out` には 4 つ分の場所がある。
        unsafe {
            let (left, right) = gather_pairs(pixels, vshrq_n_s32::<16>(x));
            let colors = Wide::colors(left)
                .mix(Wide::colors(right), Wide::ratios(fixed_ratio(x)))
                .narrow();
            vst1q_u32(out.as_mut_ptr(), colors);
        }
    }
    outs.len() * LANES
}

/// 2 つの行を同じ割合で混ぜる。書いた数を返す。残りは 4 未満。
#[target_feature(enable = "neon")]
pub fn mix_rows(upper: &[u32], lower: &[u32], ratio: u32, out: &mut [u32]) -> usize {
    let ratio = Wide::ratios(vdupq_n_u32(ratio));
    let (uppers, lowers) = (upper.as_chunks::<LANES>().0, lower.as_chunks::<LANES>().0);
    let outs = out.as_chunks_mut::<LANES>().0;
    for ((upper, lower), out) in uppers.iter().zip(lowers).zip(&mut *outs) {
        // SAFETY: どれも 4 画素分ある。
        unsafe {
            let (upper, lower) = (vld1q_u32(upper.as_ptr()), vld1q_u32(lower.as_ptr()));
            let colors = Wide::colors(upper).mix(Wide::colors(lower), ratio).narrow();
            vst1q_u32(out.as_mut_ptr(), colors);
        }
    }
    outs.len() * LANES
}

/// `(u, v)` の位置 (画素) の、滑らかに求めた色を並べる。外側は端の色が続くものとする。
/// 処理した数を返す。残りは 4 未満。
#[target_feature(enable = "neon")]
pub fn sample_points(texture: &Bitmap, u: &[f32], v: &[f32], out: &mut [u32]) -> usize {
    let (pixels, width) = (texture.pixels().as_ptr(), texture.width());
    let (right, bottom) = (vdupq_n_s32(width - 1), vdupq_n_s32(texture.height() - 1));
    let (zero, one, low) = (vdupq_n_s32(0), vdupq_n_s32(1), vdupq_n_s32(0xff));
    let position = |values: &[f32; LANES]| {
        // SAFETY: 4 つ分の値がある。
        let values = unsafe { vld1q_f32(values.as_ptr()) };
        vcvtmq_s32_f32(vsubq_f32(vmulq_n_f32(values, 256.0), vdupq_n_f32(127.5)))
    };
    let clamp = |value: int32x4_t, largest: int32x4_t| vminq_s32(vmaxq_s32(value, zero), largest);
    let ratio = |value: int32x4_t| Wide::ratios(vreinterpretq_u32_s32(vandq_s32(value, low)));
    let (u, v) = (u.as_chunks::<LANES>().0, v.as_chunks::<LANES>().0);
    let outs = out.as_chunks_mut::<LANES>().0;
    for ((u, v), out) in u.iter().zip(v).zip(&mut *outs) {
        let (u, v) = (position(u), position(v));
        let (x, y) = (vshrq_n_s32::<8>(u), vshrq_n_s32::<8>(v));
        let left = clamp(x, right);
        let next_x = clamp(vaddq_s32(x, one), right);
        let upper = vmulq_n_s32(clamp(y, bottom), width);
        let lower = vmulq_n_s32(clamp(vaddq_s32(y, one), bottom), width);
        let is_paired = vminvq_u32(vceqq_s32(next_x, vaddq_s32(left, one))) != 0;
        // SAFETY: どの位置も、画像の内側に切り詰めてある。空の画像は、呼び出し側が除く。
        let corners = unsafe {
            if is_paired {
                let (upper, lower) = (
                    gather_pairs(pixels, vaddq_s32(upper, left)),
                    gather_pairs(pixels, vaddq_s32(lower, left)),
                );
                [upper.0, upper.1, lower.0, lower.1]
            } else {
                let at = |line, x| {
                    let colors = each(vaddq_s32(line, x)).map(|index| *pixels.add(index));
                    vld1q_u32(colors.as_ptr())
                };
                [
                    at(upper, left),
                    at(upper, next_x),
                    at(lower, left),
                    at(lower, next_x),
                ]
            }
        };
        // SAFETY: 4 つ分の場所がある。
        unsafe { vst1q_u32(out.as_mut_ptr(), bilinear(corners, ratio(u), ratio(v))) };
    }
    outs.len() * LANES
}

/// 青、緑、赤、不透明度の順に並ぶ成分に、それぞれの値を掛ける。
#[target_feature(enable = "neon")]
#[inline]
fn tint(colors: &mut [u32; LANES], [red, green, blue, alpha]: [float32x4_t; 4]) {
    // SAFETY: 4 画素分ある。
    let color = unsafe { vld1q_u32(colors.as_ptr()) };
    let low = vdupq_n_u32(0xff);
    let scale = |channel: uint32x4_t, ratio: float32x4_t| {
        let value = vmulq_f32(vcvtq_f32_u32(vandq_u32(channel, low)), ratio);
        // 負の値は 0 になる。
        vminq_u32(vcvtq_u32_f32(vaddq_f32(value, vdupq_n_f32(0.5))), low)
    };
    let mut result = scale(color, blue);
    result = vsliq_n_u32::<8>(result, scale(vshrq_n_u32::<8>(color), green));
    result = vsliq_n_u32::<16>(result, scale(vshrq_n_u32::<16>(color), red));
    result = vsliq_n_u32::<24>(result, scale(vshrq_n_u32::<24>(color), alpha));
    // SAFETY: 4 画素分ある。
    unsafe { vst1q_u32(colors.as_mut_ptr(), result) };
}

/// すべての画素に同じ値を掛ける。処理した数を返す。残りは 4 未満。
#[target_feature(enable = "neon")]
pub fn tint_evenly(colors: &mut [u32], ratios: [f32; 4]) -> usize {
    let ratios = ratios.map(|ratio| vdupq_n_f32(ratio));
    let colors = colors.as_chunks_mut().0;
    colors.iter_mut().for_each(|colors| tint(colors, ratios));
    colors.len() * LANES
}

/// 画素ごとに違う値を掛ける。処理した数を返す。残りは 4 未満。
#[target_feature(enable = "neon")]
pub fn tint_all(colors: &mut [u32], ratios: [&[f32]; 4]) -> usize {
    let ratios = ratios.map(|values| values.as_chunks::<LANES>().0);
    let colors = colors.as_chunks_mut().0;
    for (index, colors) in colors.iter_mut().enumerate() {
        // SAFETY: それぞれ 4 つ分の値がある。
        tint(
            colors,
            ratios.map(|values| unsafe { vld1q_f32(values[index].as_ptr()) }),
        );
    }
    colors.len() * LANES
}

/// 不透明度を持つ画像に重ねる。不透明度には、先に `opacity / 256` を掛ける。処理した数を返す。残りは 4 未満。
#[target_feature(enable = "neon")]
pub fn over(dest: &mut [u32], source: &[u32], opacity: Option<u32>, tables: &OpacityTables) -> usize {
    let (low, opaque) = (vdupq_n_u32(0xff), vdupq_n_u32(0xff00_0000));
    let (dests, sources) = (dest.as_chunks_mut::<LANES>().0, source.as_chunks::<LANES>().0);
    let count = dests.len().min(sources.len()) * LANES;
    for (dest, source) in dests.iter_mut().zip(sources) {
        // SAFETY: どちらも 4 画素分ある。
        let (below, above) = unsafe { (vld1q_u32(dest.as_ptr()), vld1q_u32(source.as_ptr())) };
        let mut alpha = vshrq_n_u32::<24>(above);
        if let Some(opacity) = opacity {
            alpha = vshrq_n_u32::<8>(vmulq_n_u32(alpha, opacity));
        }
        let below_alpha = vshrq_n_u32::<24>(below);
        // 見えない色を重ねても、下に不透明度があれば何も変わらない。
        if vmaxvq_u32(alpha) == 0
            && (vminvq_u32(below_alpha) != 0 || vmaxvq_u32(vorrq_u32(below, above)) == 0)
        {
            continue;
        }
        let (ratio, result) = if vminvq_u32(alpha) == 0xff {
            (low, opaque)
        } else {
            let index = vreinterpretq_s32_u32(vsliq_n_u32::<8>(below_alpha, alpha));
            let values = each(index).map(|index| u32::from(tables.both[index]));
            // SAFETY: 4 つ分の値がある。
            let values = unsafe { vld1q_u32(values.as_ptr()) };
            (vandq_u32(values, low), vshlq_n_u32::<16>(values))
        };
        let color = Wide::colors(below)
            .mix(Wide::colors(above), Wide::ratios(ratio))
            .narrow();
        // SAFETY: 4 画素分ある。
        unsafe { vst1q_u32(dest.as_mut_ptr(), vbslq_u32(opaque, result, color)) };
    }
    count
}

/// Photoshop 互換の方法で重ねる。処理した数を返す。残りは 16 未満。
#[target_feature(enable = "neon")]
pub fn light(dest: &mut [u32], source: &[u32], light: Light, opacity: Option<u8>, hold_alpha: bool) -> usize {
    match light {
        Light::Normal => light_with(dest, source, opacity, hold_alpha, |below, above, alpha| {
            mix_bytes(below, above, alpha)
        }),
        Light::Add => light_with(dest, source, opacity, hold_alpha, |below, above, alpha| {
            mix_bytes(below, vqaddq_u8(below, above), alpha)
        }),
        Light::Subtract => light_with(dest, source, opacity, hold_alpha, |below, above, alpha| {
            mix_bytes(below, vqsubq_u8(below, vmvnq_u8(above)), alpha)
        }),
        Light::Multiply => light_with(dest, source, opacity, hold_alpha, |below, above, alpha| {
            mix_bytes(below, multiply(below, above), alpha)
        }),
        Light::Screen => light_with(dest, source, opacity, hold_alpha, |below, above, alpha| {
            let gain = vsubq_u8(above, multiply(below, above));
            vaddq_u8(below, multiply(gain, alpha))
        }),
    }
}

/// `a * b / 256`
#[target_feature(enable = "neon")]
#[inline]
fn multiply(a: uint8x16_t, b: uint8x16_t) -> uint8x16_t {
    let low = vmull_u8(vget_low_u8(a), vget_low_u8(b));
    vshrn_high_n_u16::<8>(vshrn_n_u16::<8>(low), vmull_high_u8(a, b))
}

/// `(a * (256 - ratio) + b * ratio) / 256`
#[target_feature(enable = "neon")]
#[inline]
fn mix_bytes(a: uint8x16_t, b: uint8x16_t, ratio: uint8x16_t) -> uint8x16_t {
    let rest = vmvnq_u8(ratio);
    let low = vmull_u8(vget_low_u8(b), vget_low_u8(ratio));
    let low = vmlal_u8(low, vget_low_u8(a), vget_low_u8(rest));
    let high = vmlal_high_u8(vmull_high_u8(b, ratio), a, rest);
    vshrn_high_n_u16::<8>(
        vshrn_n_u16::<8>(vaddw_u8(low, vget_low_u8(a))),
        vaddw_high_u8(high, a),
    )
}

/// 16 画素ずつ、成分ごとに分けて、青、緑、赤に `mix` を適用する。
#[target_feature(enable = "neon")]
#[inline]
fn light_with(
    dest: &mut [u32],
    source: &[u32],
    opacity: Option<u8>,
    hold_alpha: bool,
    mix: impl Fn(uint8x16_t, uint8x16_t, uint8x16_t) -> uint8x16_t,
) -> usize {
    let (dests, sources) = (dest.as_chunks_mut::<16>().0, source.as_chunks::<16>().0);
    let count = dests.len().min(sources.len()) * 16;
    for (dest, source) in dests.iter_mut().zip(sources) {
        // SAFETY: どちらも 16 画素分ある。
        let (below, above) = unsafe { (vld4q_u8(dest.as_ptr().cast()), vld4q_u8(source.as_ptr().cast())) };
        let kept_alpha = if hold_alpha { below.3 } else { vdupq_n_u8(0) };
        if vmaxvq_u8(above.3) == 0 {
            // SAFETY: 16 画素分ある。
            unsafe {
                vst4q_u8(
                    dest.as_mut_ptr().cast(),
                    uint8x16x4_t(below.0, below.1, below.2, kept_alpha),
                )
            };
            continue;
        }
        let alpha = opacity.map_or(above.3, |opacity| multiply(above.3, vdupq_n_u8(opacity)));
        let result = uint8x16x4_t(
            mix(below.0, above.0, alpha),
            mix(below.1, above.1, alpha),
            mix(below.2, above.2, alpha),
            kept_alpha,
        );
        // SAFETY: 16 画素分ある。
        unsafe { vst4q_u8(dest.as_mut_ptr().cast(), result) };
    }
    count
}
