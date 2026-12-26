//! 画像全体に効果をかける、プラグイン由来の処理。
//!
//! 計算式は layerExImage、layerExBTOA、layerExSave、shrinkCopy、layerExRaster に合わせている。

use rayon::prelude::*;

use crate::{Bitmap, Mask, Rect};

const COLOR: u32 = 0x00ff_ffff;
const ALPHA: u32 = 0xff00_0000;

fn channels(pixel: u32) -> [u32; 3] {
    [pixel >> 16 & 0xff, pixel >> 8 & 0xff, pixel & 0xff]
}

fn with_color(pixel: u32, [red, green, blue]: [u32; 3]) -> u32 {
    pixel & ALPHA | red << 16 | green << 8 | blue
}

/// 1 段階の丸めを伴う、不透明度の掛け算。
fn scale(value: u32, alpha: u32) -> u32 {
    let product = value * alpha;
    (product + (product >> 7)) >> 8
}

fn scale_pixel(pixel: u32, alpha: u32) -> u32 {
    match alpha {
        0 => 0,
        255 => pixel,
        _ => (0..4).fold(0, |result, index| {
            result | scale(pixel >> (index * 8) & 0xff, alpha) << (index * 8)
        }),
    }
}

/// 外側の範囲で、`clipAlphaRect` が不透明度に使う値。
#[derive(Clone, Copy)]
pub struct OutsideAlpha(pub Option<u8>);

impl Bitmap {
    fn change_colors(&mut self, area: Rect, change: impl Fn([u32; 3]) -> [u32; 3] + Sync + Send) {
        self.for_each_row(area, |_, row| {
            row.iter_mut()
                .for_each(|pixel| *pixel = with_color(*pixel, change(channels(*pixel))));
        });
    }

    /// `brightness` は -255 から 255、`contrast` は -100 から 100。
    pub fn light(&mut self, area: Rect, brightness: i32, contrast: i32) {
        let factor = (100 + contrast) as f32 / 100.0;
        let table: Vec<u32> = (0..256)
            .map(|value| {
                (((value - 128) as f32 * factor + (brightness + 128) as f32) as i32).clamp(0, 255) as u32
            })
            .collect();
        self.change_colors(area, |color| color.map(|value| table[value as usize]));
    }

    /// 色相と彩度を置き換える。
    pub fn colorize(&mut self, area: Rect, hue: i32, saturation: i32, blend: f64) {
        let ratio = (256.0 * blend.clamp(0.0, 1.0)) as u32;
        let hue = (hue & 0xff) as f32 * 360.0 / 255.0;
        let saturation = (saturation & 0xff) as f32 / 255.0;
        self.change_colors(area, |color| {
            let (max, min) = (
                color.into_iter().max().unwrap_or(0),
                color.into_iter().min().unwrap_or(0),
            );
            let lightness = (((max + min) * 255 + 255) / 510) as f32 / 255.0;
            let new = hsl_to_rgb(hue, saturation, lightness);
            if blend > 0.999 {
                return new;
            }
            std::array::from_fn(|index| (new[index] * ratio + color[index] * (256 - ratio)) >> 8)
        });
    }

    /// 色相は度、彩度と輝度は -100 から 100 で、ずらす量を指定する。
    pub fn modulate(&mut self, area: Rect, hue: i32, saturation: i32, luminance: i32) {
        let (hue, saturation, luminance) = (
            f64::from(hue) / 360.0,
            f64::from(saturation) / 100.0,
            f64::from(luminance) / 100.0,
        );
        self.change_colors(area, |color| modulate(color, hue, saturation, luminance));
    }

    /// `next` は 0 以上 1 未満の乱数を返す。
    pub fn noise(&mut self, area: Rect, level: i32, mut next: impl FnMut() -> f32) {
        let area = area.intersect(&self.bounds());
        for y in area.top..area.bottom {
            for x in area.left..area.right {
                let pixel = self.row(y)[x as usize];
                let color = channels(pixel).map(|value| {
                    (value as i32 + ((next() - 0.5) * level as f32) as i32).clamp(0, 255) as u32
                });
                self.set(x, y, with_color(pixel, color));
            }
        }
    }

    pub fn white_noise(&mut self, area: Rect, mut next: impl FnMut() -> f32) {
        let area = area.intersect(&self.bounds());
        for y in area.top..area.bottom {
            for x in area.left..area.right {
                let value = (next() * 256.0) as u32 & 0xff;
                self.set(x, y, with_color(self.row(y)[x as usize], [value; 3]));
            }
        }
    }

    /// 行ごとに左右へ波打たせて写す。
    pub fn copy_raster(
        &mut self,
        area: Rect,
        source: &Self,
        amplitude: i32,
        lines: i32,
        cycle: i32,
        time: i64,
    ) {
        if source.bounds() != self.bounds() || lines == 0 || cycle == 0 {
            return;
        }
        let step = std::f64::consts::TAU / f64::from(lines);
        let start = -step * time as f64 / f64::from(cycle) * f64::from(self.height() / 2);
        self.for_each_row(area, |y, row| {
            let shift = ((start + step * f64::from(y)).sin() * f64::from(amplitude)) as i32;
            let source = &source.row(y)[area.left as usize..area.right as usize];
            let (from, to) = ((-shift).max(0) as usize, shift.max(0) as usize);
            let length = row.len().saturating_sub(from.max(to));
            row[to..to + length].copy_from_slice(&source[from..from + length]);
        });
    }

    /// `mask` の不透明度を掛ける。`(x, y)` は書き込み先の位置。
    pub fn clip_alpha(
        &mut self,
        area: Rect,
        (x, y): (i32, i32),
        mask: &Self,
        source: Rect,
        outside: OutsideAlpha,
        is_premultiplied: bool,
    ) {
        let offset = (source.left - x, source.top - y);
        let inside = source
            .intersect(&mask.bounds())
            .offset(-offset.0, -offset.1)
            .intersect(&area);
        self.for_each_row(area, |line, row| {
            for (column, pixel) in row.iter_mut().enumerate() {
                let column = area.left + column as i32;
                let alpha = if inside.contains(column, line) {
                    mask.row(line + offset.1)[(column + offset.0) as usize] >> 24
                } else if let OutsideAlpha(Some(alpha)) = outside {
                    if !is_premultiplied {
                        *pixel = *pixel & COLOR | u32::from(alpha) << 24;
                        continue;
                    }
                    u32::from(alpha)
                } else {
                    continue;
                };
                *pixel = if is_premultiplied {
                    scale_pixel(*pixel, alpha)
                } else {
                    *pixel & COLOR | scale(*pixel >> 24, alpha) << 24
                };
            }
        });
    }

    /// `source` の青を、不透明度として写す。`offset` は読み取る位置のずれ。
    pub fn copy_blue_to_alpha(&mut self, source: &Self, offset: (i32, i32)) {
        let area = source
            .bounds()
            .offset(-offset.0, -offset.1)
            .intersect(&self.bounds());
        self.for_each_row(area, |y, row| {
            let source = &source.row(y + offset.1)[(area.left + offset.0) as usize..];
            row.iter_mut()
                .zip(source)
                .for_each(|(pixel, source)| *pixel = *pixel & COLOR | source << 24);
        });
    }

    /// 面積の平均で縮める。`target` は端数のある位置と大きさ。
    pub fn shrink(&mut self, target: [f64; 4], source: &Self, area: Rect) {
        let [x, y, width, height] = target;
        let columns = shares(x, width, area.left, area.width(), source.width(), self.width());
        let rows = shares(y, height, area.top, area.height(), source.height(), self.height());
        let (Some(first_column), Some(first_row)) = (columns.first(), rows.first()) else {
            return;
        };
        let bounds = Rect::new(
            first_column.target,
            first_row.target,
            columns.len() as i32,
            rows.len() as i32,
        );
        self.for_each_row(bounds, |y, line| {
            let row = &rows[(y - bounds.top) as usize];
            for (pixel, column) in line.iter_mut().zip(&columns) {
                let mut sums = [0u64; 4];
                for (y, vertical) in row.weights() {
                    let source = source.row(y);
                    for (x, horizontal) in column.weights() {
                        let weight = vertical * horizontal;
                        let pixel = source[x as usize];
                        sums.iter_mut()
                            .enumerate()
                            .for_each(|(index, sum)| *sum += u64::from(pixel >> (index * 8) & 0xff) * weight);
                    }
                }
                let total = row.total * column.total;
                *pixel = (0..4).fold(0, |result, index| {
                    result | ((sums[index] / total).min(255) as u32) << (index * 8)
                });
            }
        });
    }

    /// 整数分の 1 に縮める。結果は常に不透明。
    pub fn shrunk(&self, step_x: i32, step_y: i32) -> Self {
        let (width, height) = (
            (self.width() + step_x - 1) / step_x,
            (self.height() + step_y - 1) / step_y,
        );
        let mut result = Self::new(width, height, ALPHA);
        result.for_each_row(result.bounds(), |y, row| {
            let lines = y * step_y..((y + 1) * step_y).min(self.height());
            for (x, pixel) in row.iter_mut().enumerate() {
                let columns = x as i32 * step_x..((x as i32 + 1) * step_x).min(self.width());
                let mut sums = [0; 3];
                for line in lines.clone() {
                    let mut line_sums = [0; 3];
                    for pixel in &self.row(line)[columns.start as usize..columns.end as usize] {
                        channels(*pixel)
                            .iter()
                            .zip(&mut line_sums)
                            .for_each(|(value, sum)| *sum += value);
                    }
                    line_sums
                        .iter()
                        .zip(&mut sums)
                        .for_each(|(value, sum)| *sum += value / columns.len() as u32);
                }
                *pixel = with_color(ALPHA, sums.map(|sum| sum / lines.len() as u32));
            }
        });
        result
    }

    /// `is_content` を満たす画素をすべて含む範囲。
    pub fn content_area(&self, is_content: impl Fn(i32, i32, u32) -> bool + Sync) -> Option<Rect> {
        let rows = (0..self.height()).into_par_iter().filter_map(|y| {
            let row = self.row(y);
            let is_content = |(x, pixel): (usize, &u32)| is_content(x as i32, y, *pixel);
            let left = row.iter().enumerate().position(is_content)?;
            let right = row.len() - row.iter().enumerate().rev().position(is_content)?;
            Some(Rect {
                left: left as i32,
                top: y,
                right: right as i32,
                bottom: y + 1,
            })
        });
        rows.reduce_with(|area, other| area.union(&other))
    }

    /// 縁の色を、透明な部分へ `level` 画素だけ広げる。
    pub fn ooze_color(&mut self, level: i32, threshold: u32, fill: u32) {
        let (width, height) = (self.width(), self.height());
        let mut is_done = Mask::new(width, height, 0);
        for (pixel, done) in self.pixels_mut().iter_mut().zip(is_done.pixels_mut()) {
            if *pixel >> 24 >= threshold {
                *done = 1;
            } else {
                *pixel = *pixel & ALPHA | fill & COLOR;
            }
        }
        for _ in 0..level {
            let source = self.clone();
            let known = is_done.clone();
            let mut changed = Vec::new();
            for y in 0..height {
                for x in 0..width {
                    if known.row(y)[x as usize] != 0 {
                        continue;
                    }
                    let (mut sums, mut count) = ([0; 3], 0);
                    for (x, y) in [(x, y - 1), (x, y + 1), (x - 1, y), (x + 1, y)] {
                        if known.get(x, y) == Some(1) {
                            channels(source.row(y)[x as usize])
                                .iter()
                                .zip(&mut sums)
                                .for_each(|(value, sum)| *sum += value);
                            count += 1;
                        }
                    }
                    if count > 0 {
                        changed.push((
                            x,
                            y,
                            with_color(source.row(y)[x as usize], sums.map(|sum| sum / count)),
                        ));
                    }
                }
            }
            if changed.is_empty() {
                return;
            }
            for (x, y, pixel) in changed {
                self.set(x, y, pixel);
                is_done.set(x, y, 1);
            }
        }
    }
}

/// 縮めたあとの 1 画素が、元の画像のどこから何割ずつ取るか。
struct Share {
    target: i32,
    start: i32,
    end: i32,
    first: u64,
    last: u64,
    total: u64,
}

const WHOLE: u64 = 256;

impl Share {
    fn weights(&self) -> impl Iterator<Item = (i32, u64)> {
        let inner = (self.start + 1..self.end).map(|position| (position, WHOLE));
        let last = (self.end > self.start && self.last > 0).then_some((self.end, self.last));
        std::iter::once((self.start, self.first)).chain(inner).chain(last)
    }
}

fn shares(
    position: f64,
    length: f64,
    source: i32,
    source_length: i32,
    source_limit: i32,
    limit: i32,
) -> Vec<Share> {
    let ratio = f64::from(source_length) / length;
    let range = (position.floor() as i32).max(0)..((position + length).ceil() as i32).min(limit);
    let share = |target: i32| {
        let from = (f64::from(target) - position) * ratio;
        let (from, to) = (from.max(0.0), (from + ratio).min(f64::from(source_length)));
        // `end` は、少しでも含まれる最後の画素。
        let (start, end) = (from as i32, (to.ceil() as i32 - 1).max(from as i32));
        let first = if end > start {
            WHOLE - (from.fract() * WHOLE as f64) as u64
        } else {
            ((to - from) * WHOLE as f64).max(1.0) as u64
        };
        let last = if end > start {
            ((to - f64::from(end)) * WHOLE as f64) as u64
        } else {
            0
        };
        let (start, end) = (
            (start + source).clamp(0, source_limit - 1),
            (end + source).clamp(0, source_limit - 1),
        );
        let mut share = Share {
            target,
            start,
            end,
            first,
            last,
            total: 0,
        };
        share.total = share.weights().map(|(_, weight)| weight).sum();
        (from < to && share.total > 0).then_some(share)
    };
    range.filter_map(share).collect()
}

fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> [u32; 3] {
    let high = if lightness <= 0.5 {
        lightness * (1.0 + saturation)
    } else {
        lightness + saturation - lightness * saturation
    };
    let low = 2.0 * lightness - high;
    if saturation == 0.0 {
        return [(lightness * 255.0) as u32; 3];
    }
    [120.0, 0.0, -120.0].map(|shift| {
        let hue = (hue + shift).rem_euclid(360.0);
        let value = match hue {
            hue if hue < 60.0 => low + (high - low) * hue / 60.0,
            hue if hue < 180.0 => high,
            hue if hue < 240.0 => low + (high - low) * (240.0 - hue) / 60.0,
            _ => low,
        };
        (value * 255.0) as u32 & 0xff
    })
}

fn modulate(color: [u32; 3], hue_shift: f64, saturation_change: f64, luminance_change: f64) -> [u32; 3] {
    let [red, green, blue] = color.map(|value| f64::from(value) / 255.0);
    let (max, min) = (red.max(green).max(blue), red.min(green).min(blue));
    let (delta, sum) = (max - min, max + min);
    let mut luminance = sum / 2.0;
    let (mut hue, mut saturation) = (0.0, 0.0);
    if delta != 0.0 {
        saturation = if luminance < 0.5 {
            delta / sum
        } else {
            delta / (2.0 - sum)
        };
        hue = if red == max {
            (green - blue) / delta
        } else if green == max {
            2.0 + (blue - red) / delta
        } else {
            4.0 + (red - green) / delta
        } / 6.0;
    }
    hue = (hue + hue_shift).rem_euclid(1.0);
    let change = |value: f64, amount: f64| value + if amount > 0.0 { 1.0 - value } else { value } * amount;
    saturation = change(saturation, saturation_change);
    luminance = change(luminance, luminance_change);
    if saturation == 0.0 {
        return [(luminance * 255.0) as u32 & 0xff; 3];
    }
    let high = if luminance <= 0.5 {
        luminance * (1.0 + saturation)
    } else {
        luminance + saturation - luminance * saturation
    };
    let low = 2.0 * luminance - high;
    [1.0 / 3.0, 0.0, -1.0 / 3.0].map(|shift| {
        let hue = (hue + shift).rem_euclid(1.0);
        let value = match hue {
            hue if hue < 1.0 / 6.0 => low + (high - low) * hue * 6.0,
            hue if hue < 0.5 => high,
            hue if hue < 2.0 / 3.0 => low + (high - low) * (2.0 / 3.0 - hue) * 6.0,
            _ => low,
        };
        (value * 255.0) as i32 as u32 & 0xff
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_by_area_average() {
        let source = Bitmap::from_pixels(
            4,
            2,
            vec![
                0xff00_0000,
                0xff00_00ff,
                0xff00_0010,
                0xff00_0020,
                0xff00_0000,
                0xff00_00ff,
                0xff00_0010,
                0xff00_0020,
            ],
        );
        let mut target = Bitmap::new(2, 1, 0);
        target.shrink([0.0, 0.0, 2.0, 1.0], &source, source.bounds());
        assert_eq!(target.pixels(), [0xff00_007f, 0xff00_0018]);
        assert_eq!(source.shrunk(2, 2).pixels(), [0xff00_007f, 0xff00_0018]);
    }

    #[test]
    fn modulation_without_change_keeps_colors() {
        for color in [[255, 0, 0], [10, 200, 30], [128, 128, 128]] {
            let changed = modulate(color, 0.0, 0.0, 0.0);
            assert!(
                color
                    .iter()
                    .zip(&changed)
                    .all(|(before, after)| before.abs_diff(*after) <= 1),
                "{color:?} -> {changed:?}"
            );
        }
    }

    #[test]
    fn finds_content_area() {
        let mut image = Bitmap::new(5, 5, 0);
        image.set(1, 2, ALPHA);
        image.set(3, 3, ALPHA);
        assert_eq!(
            image.content_area(|_, _, pixel| pixel != 0),
            Some(Rect {
                left: 1,
                top: 2,
                right: 4,
                bottom: 4
            })
        );
        assert_eq!(Bitmap::new(2, 2, 0).content_area(|_, _, pixel| pixel != 0), None);
    }
}
