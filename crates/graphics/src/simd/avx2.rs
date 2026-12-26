//! AVX2 での計算。どの関数も、`is_available` を確かめてから呼ぶ。

use std::arch::x86_64::*;

use super::{LANES, Light, RowSteps, Walk};
use crate::{Bitmap, tables::OpacityTables};

/// `a + (b - a) * ratio / 256`。各成分は 16 ビットで、`ratio` は 0 から 256。
/// 途中の値は 16 ビットを超えて折り返すが、和は必ず収まる。
#[target_feature(enable = "avx2")]
#[inline]
fn lerp(a: __m256i, b: __m256i, ratio: __m256i) -> __m256i {
    let change = _mm256_mullo_epi16(_mm256_sub_epi16(b, a), ratio);
    _mm256_srli_epi16::<8>(_mm256_add_epi16(_mm256_slli_epi16::<8>(a), change))
}

/// 8 画素を、16 ビットの成分 4 つずつに広げたもの。
#[derive(Clone, Copy)]
struct Wide(__m256i, __m256i);

impl Wide {
    #[target_feature(enable = "avx2")]
    #[inline]
    fn colors(colors: __m256i) -> Self {
        let zero = _mm256_setzero_si256();
        Self(
            _mm256_unpacklo_epi8(colors, zero),
            _mm256_unpackhi_epi8(colors, zero),
        )
    }

    /// 画素ごとの割合を、4 つの成分すべてに置く。
    #[target_feature(enable = "avx2")]
    #[inline]
    fn ratios(ratios: __m256i) -> Self {
        let both = _mm256_or_si256(ratios, _mm256_slli_epi32::<16>(ratios));
        Self(
            _mm256_unpacklo_epi32(both, both),
            _mm256_unpackhi_epi32(both, both),
        )
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    fn mix(self, other: Self, ratio: Self) -> Self {
        Self(lerp(self.0, other.0, ratio.0), lerp(self.1, other.1, ratio.1))
    }

    /// `self * other / 256`
    #[target_feature(enable = "avx2")]
    #[inline]
    fn multiply(self, other: Self) -> Self {
        Self(
            _mm256_srli_epi16::<8>(_mm256_mullo_epi16(self.0, other.0)),
            _mm256_srli_epi16::<8>(_mm256_mullo_epi16(self.1, other.1)),
        )
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    fn narrow(self) -> __m256i {
        _mm256_packus_epi16(self.0, self.1)
    }
}

/// 左上、右上、左下、右下の順の 4 画素。
type Corners = [__m256i; 4];

#[target_feature(enable = "avx2")]
#[inline]
fn bilinear(
    [upper_left, upper_right, lower_left, lower_right]: Corners,
    ratio_x: Wide,
    ratio_y: Wide,
) -> __m256i {
    let upper = Wide::colors(upper_left).mix(Wide::colors(upper_right), ratio_x);
    let lower = Wide::colors(lower_left).mix(Wide::colors(lower_right), ratio_x);
    upper.mix(lower, ratio_y).narrow()
}

/// 16.16 の固定小数点の端数を、0 から 256 の割合にする。
#[target_feature(enable = "avx2")]
#[inline]
fn fixed_ratio(value: __m256i) -> __m256i {
    let ratio = _mm256_and_si256(_mm256_srli_epi32::<8>(value), _mm256_set1_epi32(0xff));
    _mm256_add_epi32(ratio, _mm256_srli_epi32::<7>(ratio))
}

/// `index` の画素と、その右隣の画素。
///
/// # Safety
/// `index` は負でなく、右隣も含めて `pixels` の中にあること。
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn gather_pairs(pixels: *const u32, index: __m256i) -> (__m256i, __m256i) {
    // SAFETY: 呼び出し側が範囲を保証する。
    let (first, second) = unsafe {
        (
            _mm256_i32gather_epi64::<4>(pixels.cast(), _mm256_castsi256_si128(index)),
            _mm256_i32gather_epi64::<4>(pixels.cast(), _mm256_extracti128_si256::<1>(index)),
        )
    };
    let (first, second) = (_mm256_castsi256_ps(first), _mm256_castsi256_ps(second));
    let left = _mm256_castps_si256(_mm256_shuffle_ps::<0x88>(first, second));
    let right = _mm256_castps_si256(_mm256_shuffle_ps::<0xdd>(first, second));
    (
        _mm256_permute4x64_epi64::<0xd8>(left),
        _mm256_permute4x64_epi64::<0xd8>(right),
    )
}

#[target_feature(enable = "avx2")]
#[inline]
fn counting() -> __m256i {
    _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7)
}

impl Walk {
    #[target_feature(enable = "avx2")]
    #[inline]
    fn at(self, index: usize) -> (__m256i, __m256i) {
        let along = |start: i32, step: i32| {
            // 最後の画素より先の位置は使わないので、折り返してもよい。
            let start = start.wrapping_add(step.wrapping_mul(index as i32));
            _mm256_add_epi32(
                _mm256_set1_epi32(start),
                _mm256_mullo_epi32(_mm256_set1_epi32(step), counting()),
            )
        };
        (along(self.x, self.step_x), along(self.y, self.step_y))
    }
}

/// 画像を斜めにたどって、滑らかに拡大や縮小をした色を並べる。書いた数を返す。残りは 8 未満。
///
/// # Safety
/// `out` のすべての位置で、周りの 4 画素が `source` の中にあること。
#[target_feature(enable = "avx2")]
pub unsafe fn sample_walk(source: &Bitmap, walk: Walk, out: &mut [u32]) -> usize {
    let (pixels, width) = (source.pixels().as_ptr(), source.width());
    let outs = out.as_chunks_mut::<LANES>().0;
    for (index, out) in outs.iter_mut().enumerate() {
        let (x, y) = walk.at(index * LANES);
        let index = _mm256_add_epi32(
            _mm256_mullo_epi32(_mm256_srai_epi32::<16>(y), _mm256_set1_epi32(width)),
            _mm256_srai_epi32::<16>(x),
        );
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
        // SAFETY: 8 つ分の場所がある。
        unsafe { _mm256_storeu_si256(out.as_mut_ptr().cast(), colors) };
    }
    outs.len() * LANES
}

/// 1 つの行をたどって、横にだけ滑らかに補間した色を並べる。書いた数を返す。残りは 8 未満。
///
/// # Safety
/// `out` のすべての位置で、右隣も含めて `row` の中にあること。
#[target_feature(enable = "avx2")]
pub unsafe fn sample_row(row: &[u32], steps: &RowSteps, out: &mut [u32]) -> usize {
    let pixels = row.as_ptr();
    // 元の画素を飛ばさずに進むなら、8 画素分が連続した 9 画素に収まる。
    let walk = steps.walk;
    let is_dense = (0..=0x1_0000).contains(&walk.step_x);
    let outs = out.as_chunks_mut::<LANES>().0;
    for (index, out) in outs.iter_mut().enumerate() {
        let x = walk.at(index * LANES).0;
        let column = _mm256_srai_epi32::<16>(x);
        let first = _mm256_cvtsi256_si32(column) as usize;
        let (left, right) = if is_dense && first + LANES < row.len() {
            let offset = _mm256_sub_epi32(column, _mm256_broadcastd_epi32(_mm256_castsi256_si128(column)));
            // SAFETY: 読む 9 画素は `row` の中にある。
            let load = |index: usize| unsafe {
                _mm256_permutevar8x32_epi32(_mm256_loadu_si256(pixels.add(index).cast()), offset)
            };
            (load(first), load(first + 1))
        } else {
            // SAFETY: 呼び出し側が範囲を保証する。
            unsafe { gather_pairs(pixels, column) }
        };
        let colors = Wide::colors(left)
            .mix(Wide::colors(right), Wide::ratios(fixed_ratio(x)))
            .narrow();
        // SAFETY: 8 つ分の場所がある。
        unsafe { _mm256_storeu_si256(out.as_mut_ptr().cast(), colors) };
    }
    outs.len() * LANES
}

/// 2 つの行を同じ割合で混ぜる。書いた数を返す。残りは 8 未満。
#[target_feature(enable = "avx2")]
pub fn mix_rows(upper: &[u32], lower: &[u32], ratio: u32, out: &mut [u32]) -> usize {
    let ratio = Wide::ratios(_mm256_set1_epi32(ratio as i32));
    let (uppers, lowers) = (upper.as_chunks::<LANES>().0, lower.as_chunks::<LANES>().0);
    let outs = out.as_chunks_mut::<LANES>().0;
    for ((upper, lower), out) in uppers.iter().zip(lowers).zip(&mut *outs) {
        // SAFETY: どれも 8 画素分ある。
        unsafe {
            let upper = _mm256_loadu_si256(upper.as_ptr().cast());
            let lower = _mm256_loadu_si256(lower.as_ptr().cast());
            let colors = Wide::colors(upper).mix(Wide::colors(lower), ratio).narrow();
            _mm256_storeu_si256(out.as_mut_ptr().cast(), colors);
        }
    }
    outs.len() * LANES
}

/// `(u, v)` の位置 (画素) の、滑らかに求めた色を並べる。外側は端の色が続くものとする。
/// 端数も含めて処理し、その数を返す。
#[target_feature(enable = "avx2")]
pub fn sample_points(texture: &Bitmap, u: &[f32], v: &[f32], out: &mut [u32]) -> usize {
    let count = out.len();
    let ((u, last_u), (v, last_v), (out, last)) = (u.as_chunks(), v.as_chunks(), out.as_chunks_mut());
    sample_lanes(texture, u, v, out);
    if !last.is_empty() {
        let pad =
            |values: &[f32]| std::array::from_fn(|index| values.get(index).copied().unwrap_or(values[0]));
        let mut colors = [[0; LANES]];
        sample_lanes(texture, &[pad(last_u)], &[pad(last_v)], &mut colors);
        last.copy_from_slice(&colors[0][..last.len()]);
    }
    count
}

#[target_feature(enable = "avx2")]
fn sample_lanes(texture: &Bitmap, u: &[[f32; LANES]], v: &[[f32; LANES]], out: &mut [[u32; LANES]]) {
    let (pixels, width) = (texture.pixels().as_ptr(), texture.width());
    let (right, bottom) = (
        _mm256_set1_epi32(width - 1),
        _mm256_set1_epi32(texture.height() - 1),
    );
    let (zero, one) = (_mm256_setzero_si256(), _mm256_set1_epi32(1));
    let position = |values: &[f32; LANES]| {
        // SAFETY: 8 つ分の値がある。
        let values = unsafe { _mm256_loadu_ps(values.as_ptr()) };
        let values = _mm256_sub_ps(
            _mm256_mul_ps(values, _mm256_set1_ps(256.0)),
            _mm256_set1_ps(127.5),
        );
        _mm256_cvttps_epi32(_mm256_floor_ps(values))
    };
    let clamp = |value: __m256i, largest: __m256i| _mm256_min_epi32(_mm256_max_epi32(value, zero), largest);
    for ((u, v), out) in u.iter().zip(v).zip(out) {
        let (u, v) = (position(u), position(v));
        let low = _mm256_set1_epi32(0xff);
        let ratios = (
            Wide::ratios(_mm256_and_si256(u, low)),
            Wide::ratios(_mm256_and_si256(v, low)),
        );
        let (x, y) = (_mm256_srai_epi32::<8>(u), _mm256_srai_epi32::<8>(v));
        let (left, top) = (clamp(x, right), clamp(y, bottom));
        let next_x = clamp(_mm256_add_epi32(x, one), right);
        let next_y = clamp(_mm256_add_epi32(y, one), bottom);
        let line = |y: __m256i| _mm256_mullo_epi32(y, _mm256_set1_epi32(width));
        let (upper, lower) = (line(top), line(next_y));
        let is_paired = _mm256_movemask_epi8(_mm256_cmpeq_epi32(next_x, _mm256_add_epi32(left, one))) == -1;
        // SAFETY: どの位置も、画像の内側に切り詰めてある。空の画像は、呼び出し側が除く。
        let corners = unsafe {
            if is_paired {
                let (upper, lower) = (
                    gather_pairs(pixels, _mm256_add_epi32(upper, left)),
                    gather_pairs(pixels, _mm256_add_epi32(lower, left)),
                );
                [upper.0, upper.1, lower.0, lower.1]
            } else {
                let at = |line, x| _mm256_i32gather_epi32::<4>(pixels.cast(), _mm256_add_epi32(line, x));
                [
                    at(upper, left),
                    at(upper, next_x),
                    at(lower, left),
                    at(lower, next_x),
                ]
            }
        };
        let colors = bilinear(corners, ratios.0, ratios.1);
        // SAFETY: 8 つ分の場所がある。
        unsafe { _mm256_storeu_si256(out.as_mut_ptr().cast(), colors) };
    }
}

/// 青、緑、赤、不透明度の順に並ぶ成分に、それぞれの値を掛ける。
#[target_feature(enable = "avx2")]
#[inline]
fn tint(colors: &mut [u32; LANES], [red, green, blue, alpha]: [__m256; 4]) {
    // SAFETY: 8 画素分ある。
    let color = unsafe { _mm256_loadu_si256(colors.as_ptr().cast()) };
    let low = _mm256_set1_epi32(0xff);
    let scale = |channel: __m256i, ratio: __m256| {
        let value = _mm256_add_ps(
            _mm256_mul_ps(_mm256_cvtepi32_ps(_mm256_and_si256(channel, low)), ratio),
            _mm256_set1_ps(0.5),
        );
        _mm256_min_epu32(
            _mm256_cvttps_epi32(_mm256_max_ps(value, _mm256_setzero_ps())),
            low,
        )
    };
    let red = _mm256_slli_epi32::<16>(scale(_mm256_srli_epi32::<16>(color), red));
    let green = _mm256_slli_epi32::<8>(scale(_mm256_srli_epi32::<8>(color), green));
    let alpha = _mm256_slli_epi32::<24>(scale(_mm256_srli_epi32::<24>(color), alpha));
    let color = _mm256_or_si256(
        _mm256_or_si256(red, green),
        _mm256_or_si256(scale(color, blue), alpha),
    );
    // SAFETY: 8 画素分ある。
    unsafe { _mm256_storeu_si256(colors.as_mut_ptr().cast(), color) };
}

/// すべての画素に同じ値を掛ける。処理した数を返す。残りは 8 未満。
#[target_feature(enable = "avx2")]
pub fn tint_evenly(colors: &mut [u32], ratios: [f32; 4]) -> usize {
    let ratios = ratios.map(|ratio| _mm256_set1_ps(ratio));
    let colors = colors.as_chunks_mut().0;
    colors.iter_mut().for_each(|colors| tint(colors, ratios));
    colors.len() * LANES
}

/// 画素ごとに違う値を掛ける。処理した数を返す。残りは 8 未満。
#[target_feature(enable = "avx2")]
pub fn tint_all(colors: &mut [u32], ratios: [&[f32]; 4]) -> usize {
    let ratios = ratios.map(|values| values.as_chunks::<LANES>().0);
    let colors = colors.as_chunks_mut().0;
    for (index, colors) in colors.iter_mut().enumerate() {
        // SAFETY: それぞれ 8 つ分の値がある。
        tint(
            colors,
            ratios.map(|values| unsafe { _mm256_loadu_ps(values[index].as_ptr()) }),
        );
    }
    colors.len() * LANES
}

/// 不透明度を持つ画像に重ねる。不透明度には、先に `opacity / 256` を掛ける。処理した数を返す。残りは 8 未満。
#[target_feature(enable = "avx2")]
pub fn over(dest: &mut [u32], source: &[u32], opacity: Option<u32>, tables: &OpacityTables) -> usize {
    let zero = _mm256_setzero_si256();
    let low = _mm256_set1_epi32(0xff);
    let opaque = _mm256_set1_epi32(0xff00_0000_u32 as i32);
    let (dests, sources) = (dest.as_chunks_mut::<LANES>().0, source.as_chunks::<LANES>().0);
    let count = dests.len().min(sources.len()) * LANES;
    for (dest, source) in dests.iter_mut().zip(sources) {
        // SAFETY: どちらも 8 画素分ある。
        let (below, above) = unsafe {
            (
                _mm256_loadu_si256(dest.as_ptr().cast()),
                _mm256_loadu_si256(source.as_ptr().cast()),
            )
        };
        let mut alpha = _mm256_srli_epi32::<24>(above);
        if let Some(opacity) = opacity {
            alpha = _mm256_srli_epi32::<8>(_mm256_mullo_epi32(alpha, _mm256_set1_epi32(opacity as i32)));
        }
        let below_alpha = _mm256_srli_epi32::<24>(below);
        if _mm256_testz_si256(alpha, alpha) == 1 {
            let is_empty = _mm256_movemask_epi8(_mm256_cmpeq_epi32(below_alpha, zero));
            let both = _mm256_or_si256(below, above);
            // 見えない色を重ねても、下に不透明度があれば何も変わらない。
            if is_empty == 0 || _mm256_testz_si256(both, both) == 1 {
                continue;
            }
        }
        let (ratio, result) = if _mm256_movemask_epi8(_mm256_cmpeq_epi32(alpha, low)) == -1 {
            (low, opaque)
        } else {
            let index = _mm256_or_si256(_mm256_slli_epi32::<8>(alpha), below_alpha);
            // SAFETY: 添字は 16 ビットに収まり、表には余分な 1 つがある。
            let values = unsafe { _mm256_i32gather_epi32::<2>(tables.both.as_ptr().cast(), index) };
            let result = _mm256_and_si256(_mm256_slli_epi32::<16>(values), opaque);
            (_mm256_and_si256(values, low), result)
        };
        let color = Wide::colors(below)
            .mix(Wide::colors(above), Wide::ratios(ratio))
            .narrow();
        let color = _mm256_or_si256(_mm256_andnot_si256(opaque, color), result);
        // SAFETY: 8 画素分ある。
        unsafe { _mm256_storeu_si256(dest.as_mut_ptr().cast(), color) };
    }
    count
}

/// Photoshop 互換の方法で重ねる。処理した数を返す。残りは 8 未満。
#[target_feature(enable = "avx2")]
pub fn light(dest: &mut [u32], source: &[u32], light: Light, opacity: Option<u8>, hold_alpha: bool) -> usize {
    match light {
        Light::Normal => light_with(dest, source, opacity, hold_alpha, |below, above, alpha| {
            Wide::colors(below).mix(Wide::colors(above), alpha)
        }),
        Light::Add => light_with(dest, source, opacity, hold_alpha, |below, above, alpha| {
            Wide::colors(below).mix(Wide::colors(_mm256_adds_epu8(below, above)), alpha)
        }),
        Light::Subtract => light_with(dest, source, opacity, hold_alpha, |below, above, alpha| {
            let inverted = _mm256_xor_si256(above, _mm256_set1_epi8(-1));
            Wide::colors(below).mix(Wide::colors(_mm256_subs_epu8(below, inverted)), alpha)
        }),
        Light::Multiply => light_with(dest, source, opacity, hold_alpha, |below, above, alpha| {
            let below = Wide::colors(below);
            below.mix(below.multiply(Wide::colors(above)), alpha)
        }),
        Light::Screen => light_with(dest, source, opacity, hold_alpha, |below, above, alpha| {
            let (below, above) = (Wide::colors(below), Wide::colors(above));
            let product = below.multiply(above);
            let gain = Wide(
                _mm256_sub_epi16(above.0, product.0),
                _mm256_sub_epi16(above.1, product.1),
            )
            .multiply(alpha);
            Wide(
                _mm256_add_epi16(below.0, gain.0),
                _mm256_add_epi16(below.1, gain.1),
            )
        }),
    }
}

/// 8 画素ずつ `mix` を適用する。不透明度は後から置き換える。
#[target_feature(enable = "avx2")]
#[inline]
fn light_with(
    dest: &mut [u32],
    source: &[u32],
    opacity: Option<u8>,
    hold_alpha: bool,
    mix: impl Fn(__m256i, __m256i, Wide) -> Wide,
) -> usize {
    let alpha_mask = _mm256_set1_epi32(0xff00_0000_u32 as i32);
    let (dests, sources) = (dest.as_chunks_mut::<LANES>().0, source.as_chunks::<LANES>().0);
    let count = dests.len().min(sources.len()) * LANES;
    for (dest, source) in dests.iter_mut().zip(sources) {
        // SAFETY: どちらも 8 画素分ある。
        let (below, above) = unsafe {
            (
                _mm256_loadu_si256(dest.as_ptr().cast()),
                _mm256_loadu_si256(source.as_ptr().cast()),
            )
        };
        let mut alpha = _mm256_srli_epi32::<24>(above);
        if let Some(opacity) = opacity {
            alpha = _mm256_srli_epi32::<8>(_mm256_mullo_epi16(alpha, _mm256_set1_epi32(i32::from(opacity))));
        }
        let color = mix(below, above, Wide::ratios(alpha)).narrow();
        let mut result = _mm256_andnot_si256(alpha_mask, color);
        if hold_alpha {
            result = _mm256_or_si256(result, _mm256_and_si256(alpha_mask, below));
        }
        // SAFETY: 8 画素分ある。
        unsafe { _mm256_storeu_si256(dest.as_mut_ptr().cast(), result) };
    }
    count
}
