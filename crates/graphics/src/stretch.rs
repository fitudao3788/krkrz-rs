//! 拡大縮小。

use std::{f32::consts::PI, ops::Range};

use rayon::prelude::*;

use crate::{
    Bitmap, Blend, Rect,
    affine::{Affine, can_smooth},
    blend::blend_row,
};

const TYPE_MASK: i64 = 0xffff;
const BEYOND_AREA: i64 = 0x1_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Filter {
    Linear,
    /// 値はシャープさ。
    Cubic(f32),
    Lanczos(f32),
    Spline16,
    Spline36,
    AreaAverage,
    Gaussian,
    BlackmanSinc,
}

impl Filter {
    fn from_type(kind: i64, option: f64) -> Option<Self> {
        Some(match kind & TYPE_MASK {
            2 | 4 => Self::Linear,
            3 | 5 => Self::Cubic(option as f32),
            6 | 7 => Self::Lanczos(2.0),
            8 | 9 => Self::Lanczos(3.0),
            10 | 11 => Self::Spline16,
            12 | 13 => Self::Spline36,
            14 | 15 => Self::AreaAverage,
            16 | 17 => Self::Gaussian,
            18 | 19 => Self::BlackmanSinc,
            _ => return None,
        })
    }

    fn range(self) -> f32 {
        match self {
            Self::Linear => 1.0,
            Self::Cubic(_) | Self::Spline16 | Self::Gaussian => 2.0,
            Self::Lanczos(tap) => tap,
            Self::Spline36 => 3.0,
            Self::BlackmanSinc => 4.0,
            Self::AreaAverage => 0.5,
        }
    }

    fn weight(self, x: f32) -> f32 {
        let x = x.abs();
        let polynomial = |a: f32, b: f32, c: f32, d: f32| ((a * x + b) * x + c) * x + d;
        match self {
            Self::Linear => (1.0 - x).max(0.0),
            Self::Cubic(sharpness) => match x {
                ..=1.0 => polynomial(sharpness + 2.0, -(sharpness + 3.0), 0.0, 1.0),
                ..=2.0 => polynomial(sharpness, -5.0 * sharpness, 8.0 * sharpness, -4.0 * sharpness),
                _ => 0.0,
            },
            Self::Lanczos(_) if x < f32::EPSILON => 1.0,
            Self::Lanczos(tap) if x < tap => (PI * x).sin() * (PI * x / tap).sin() * tap / (PI * PI * x * x),
            Self::Lanczos(_) => 0.0,
            Self::Spline16 => match x {
                ..=1.0 => polynomial(1.0, -9.0 / 5.0, -1.0 / 5.0, 1.0),
                ..=2.0 => polynomial(-1.0 / 3.0, 9.0 / 5.0, -46.0 / 15.0, 8.0 / 5.0),
                _ => 0.0,
            },
            Self::Spline36 => match x {
                ..=1.0 => polynomial(13.0 / 11.0, -453.0 / 209.0, -3.0 / 209.0, 1.0),
                ..=2.0 => polynomial(-6.0 / 11.0, 612.0 / 209.0, -1038.0 / 209.0, 540.0 / 209.0),
                ..=3.0 => polynomial(1.0 / 11.0, -159.0 / 209.0, 434.0 / 209.0, -384.0 / 209.0),
                _ => 0.0,
            },
            Self::AreaAverage => 1.0,
            Self::Gaussian => (-2.0 * x * x).exp() * (2.0 / PI).sqrt(),
            Self::BlackmanSinc if x < f32::EPSILON => 1.0,
            Self::BlackmanSinc => {
                let window = 0.42 + 0.5 * (PI * x / 4.0).cos() + 0.08 * (PI * x / 2.0).cos();
                window * (PI * x).sin() / (PI * x)
            }
        }
    }
}

/// 転送先の 1 画素を作るための、転送元の範囲とそれぞれの重み。
struct Contribution {
    start: usize,
    weights: Vec<f32>,
}

/// `source` を `length` 画素に伸び縮みさせるときの、`wanted` 番目の画素の作り方。
fn contributions(filter: Filter, source: Range<i32>, length: i32, wanted: Range<i32>) -> Vec<Contribution> {
    let source_length = source.end - source.start;
    let ratio = source_length as f32 / length as f32;
    let (range, step) = if source_length <= length {
        (filter.range(), 1.0)
    } else {
        (filter.range() * ratio, 1.0 / ratio)
    };
    wanted
        .map(|index| {
            let mut weights = Vec::new();
            let start;
            if filter == Filter::AreaAverage {
                // 画素の境目をまたぐ部分は、重なる長さに応じて分ける。
                let (from, to) = (
                    i64::from(index) * i64::from(source_length),
                    i64::from(index + 1) * i64::from(source_length),
                );
                let unit = i64::from(length);
                let (first, last) = (from / unit, (to + unit - 1) / unit);
                start = source.start + first as i32;
                weights.extend(
                    (first..last).map(|pixel| {
                        (to.min((pixel + 1) * unit) - from.max(pixel * unit)) as f32 / unit as f32
                    }),
                );
            } else {
                let center = (index as f32 + 0.5) * ratio + source.start as f32;
                let (left, right) = ((center - range).floor() as i32, (center + range).floor() as i32);
                start = left.clamp(source.start, source.end - 1);
                let end = right.clamp(start + 1, source.end);
                weights.resize((end - start) as usize, 0.0);
                for pixel in left..right {
                    // はみ出した分は端の画素に足す。
                    let slot = pixel.clamp(start, end - 1) - start;
                    weights[slot as usize] += filter.weight((pixel as f32 + 0.5 - center) * step);
                }
            }
            let sum: f32 = weights.iter().sum();
            let scale = if sum < f32::EPSILON { 0.0 } else { 1.0 / sum };
            weights.iter_mut().for_each(|weight| *weight *= scale);
            Contribution {
                start: start as usize,
                weights,
            }
        })
        .collect()
}

fn unpack(color: u32) -> [f32; 4] {
    color.to_le_bytes().map(f32::from)
}

fn pack(channels: [f32; 4]) -> u32 {
    u32::from_le_bytes(channels.map(|channel| channel as u8))
}

fn add_scaled(sum: &mut [f32; 4], color: [f32; 4], weight: f32) {
    for (sum, channel) in sum.iter_mut().zip(color) {
        *sum += channel * weight;
    }
}

fn resample(source: &Bitmap, source_area: Rect, size: (i32, i32), wanted: Rect, filter: Filter) -> Bitmap {
    let columns = contributions(filter, 0..source_area.width(), size.0, wanted.left..wanted.right);
    let rows = contributions(
        filter,
        source_area.top..source_area.bottom,
        size.1,
        wanted.top..wanted.bottom,
    );
    let used = source_area.left as usize..source_area.right as usize;
    let mut pixels = vec![0u32; columns.len() * rows.len()];
    pixels.par_chunks_mut(columns.len()).zip(&rows).for_each_init(
        || vec![[0f32; 4]; used.len()],
        |line, (out, row)| {
            line.fill([0.0; 4]);
            for (index, &weight) in row.weights.iter().enumerate() {
                let from = &source.row((row.start + index) as i32)[used.clone()];
                for (sum, &color) in line.iter_mut().zip(from) {
                    add_scaled(sum, unpack(color), weight);
                }
            }
            // 原作は、縦方向の結果を整数に丸めてから横方向を計算する。
            line.iter_mut()
                .for_each(|color| *color = color.map(|channel| f32::from(channel as u8)));
            for (out, column) in out.iter_mut().zip(&columns) {
                let mut sum = [0.0; 4];
                for (color, &weight) in line[column.start..].iter().zip(&column.weights) {
                    add_scaled(&mut sum, *color, weight);
                }
                *out = pack(sum);
            }
        },
    );
    Bitmap::from_pixels(wanted.width(), wanted.height(), pixels)
}

impl Bitmap {
    /// `kind` は吉里吉里の `stNearest` などの値。`dest_area` の幅や高さが負なら反転する。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_stretched(
        &mut self,
        clip: Rect,
        dest_area: Rect,
        source: &Bitmap,
        source_area: Rect,
        blend: Blend,
        kind: i64,
        option: f64,
    ) {
        let clip = clip.intersect(&self.bounds());
        if dest_area.width() == 0 || dest_area.height() == 0 || source_area.is_empty() || clip.is_empty() {
            return;
        }
        let is_same_size =
            (dest_area.width(), dest_area.height()) == (source_area.width(), source_area.height());
        if is_same_size && clip.contains_rect(&dest_area) {
            return self.draw(dest_area.left, dest_area.top, source, source_area, blend);
        }
        let filter = Filter::from_type(kind, option);
        let is_inside = source.bounds().contains_rect(&source_area);
        if let Some(filter) = filter
            && !dest_area.is_empty()
            && is_inside
        {
            let filter = match filter {
                Filter::AreaAverage
                    if dest_area.width() > source_area.width()
                        || dest_area.height() > source_area.height() =>
                {
                    Filter::Linear
                }
                filter => filter,
            };
            let area = dest_area.intersect(&clip);
            if area.is_empty() {
                return;
            }
            let wanted = area.offset(-dest_area.left, -dest_area.top);
            let resized = resample(
                source,
                source_area,
                (dest_area.width(), dest_area.height()),
                wanted,
                filter,
            );
            self.combine(area.left, area.top, &resized, resized.bounds(), |dest, source| {
                blend_row(dest, source, blend);
            });
            return;
        }
        let edge = |value: i32| f64::from(value) - 0.5;
        let affine = Affine {
            corners: [
                (edge(dest_area.left), edge(dest_area.top)),
                (edge(dest_area.right), edge(dest_area.top)),
                (edge(dest_area.left), edge(dest_area.bottom)),
            ],
            is_smooth: kind & TYPE_MASK != 0 && can_smooth(&blend),
            beyond_area: kind & BEYOND_AREA != 0,
            clear: None,
        };
        self.draw_affine(clip, source, source_area, &affine, blend);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stretch(kind: i64, source: &Bitmap, width: i32, height: i32) -> Bitmap {
        let mut dest = Bitmap::new(width, height, 0);
        dest.draw_stretched(
            dest.bounds(),
            dest.bounds(),
            source,
            source.bounds(),
            Blend::COPY,
            kind,
            -1.0,
        );
        dest
    }

    #[test]
    fn flat_images_stay_flat() {
        let source = Bitmap::new(7, 5, 0xff80_4020);
        for kind in 0..20 {
            for (width, height) in [(3, 2), (20, 11)] {
                for &pixel in stretch(kind, &source, width, height).pixels() {
                    let close = pixel
                        .to_le_bytes()
                        .iter()
                        .zip([0x20, 0x40, 0x80, 0xff])
                        .all(|(a, b)| a.abs_diff(b) <= 2);
                    assert!(close, "種類 {kind}: {pixel:08x}");
                }
            }
        }
    }

    #[test]
    fn averages_areas() {
        let source = Bitmap::from_pixels(4, 1, vec![0, 100, 200, 100]);
        assert_eq!(stretch(14, &source, 2, 1).pixels(), [50, 150]);
    }

    #[test]
    fn mirrors_negative_sizes() {
        let source = Bitmap::from_pixels(3, 1, vec![1, 2, 3]);
        let mut dest = Bitmap::new(3, 1, 0);
        let area = Rect {
            left: 3,
            top: 0,
            right: 0,
            bottom: 1,
        };
        dest.draw_stretched(dest.bounds(), area, &source, source.bounds(), Blend::COPY, 0, 0.0);
        assert_eq!(dest.pixels(), [3, 2, 1]);
    }
}
