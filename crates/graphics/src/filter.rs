//! ぼかしや色の調整。

use crate::{
    Bitmap, Rect,
    blend::premultiply,
    tables::{DIVIDE, RECIPROCAL},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gamma {
    pub gamma: f64,
    pub floor: i32,
    pub ceiling: i32,
}

impl Gamma {
    pub const UNCHANGED: Self = Self {
        gamma: 1.0,
        floor: 0,
        ceiling: 255,
    };

    fn table(&self) -> [u32; 256] {
        let range = f64::from(self.ceiling - self.floor);
        std::array::from_fn(|value| {
            let rate = (value as f64 / 255.0).powf(1.0 / self.gamma);
            (rate * range + 0.5 + f64::from(self.floor)).clamp(0.0, 255.0) as u32
        })
    }
}

impl Bitmap {
    /// 赤、緑、青の順に調整の内容を渡す。
    pub fn adjust_gamma(&mut self, area: Rect, gammas: [Gamma; 3], is_premultiplied: bool) {
        if gammas == [Gamma::UNCHANGED; 3] {
            return;
        }
        let [red, green, blue] = gammas.map(|gamma| gamma.table());
        let tables = [&blue, &green, &red];
        let plain = |pixel: u32| {
            tables
                .iter()
                .enumerate()
                .fold(pixel & 0xff00_0000, |result, (index, table)| {
                    result | table[(pixel >> (index * 8) & 0xff) as usize] << (index * 8)
                })
        };
        let premultiplied = |pixel: u32| {
            let alpha = pixel >> 24;
            let scale = alpha + (alpha >> 7);
            tables
                .iter()
                .enumerate()
                .fold(pixel & 0xff00_0000, |result, (index, table)| {
                    let value = pixel >> (index * 8) & 0xff;
                    let adjusted = if value > alpha {
                        ((table[255] * scale) >> 8) + value - alpha
                    } else {
                        (table[((RECIPROCAL[alpha as usize] * value) >> 8).min(255) as usize] * scale) >> 8
                    };
                    result | adjusted.min(255) << (index * 8)
                })
        };
        self.for_each_row(area, |_, line| {
            for pixel in line {
                *pixel = match *pixel >> 24 {
                    0 if !is_premultiplied || *pixel == 0 => continue,
                    255 => plain(*pixel),
                    _ if is_premultiplied => premultiplied(*pixel),
                    _ => plain(*pixel),
                };
            }
        });
    }

    pub fn gray_scale(&mut self, area: Rect) {
        self.for_each_row(area, |_, line| {
            for pixel in line {
                let [blue, green, red, _] = pixel.to_le_bytes().map(u32::from);
                *pixel = *pixel & 0xff00_0000 | (((blue * 19 + green * 183 + red * 54) >> 8) * 0x01_0101);
            }
        });
    }

    /// 色に不透明度を掛けた形式にする。
    pub fn premultiply(&mut self) {
        self.for_each_row(self.bounds(), |_, line| {
            line.iter_mut().for_each(|pixel| *pixel = premultiply(*pixel))
        });
    }

    /// `premultiply` の逆。
    pub fn unpremultiply(&mut self) {
        let table = &**DIVIDE;
        self.for_each_row(self.bounds(), |_, line| {
            for pixel in line {
                let row = (*pixel >> 24) << 8;
                *pixel = [0, 8, 16].iter().fold(*pixel & 0xff00_0000, |result, shift| {
                    result | u32::from(table[(row | *pixel >> shift & 0xff) as usize]) << shift
                });
            }
        });
    }

    /// 周りの画素の平均を取る。`with_alpha` なら、透明な画素の色が混ざらないようにする。
    pub fn box_blur(&mut self, area: Rect, horizontal: i32, vertical: i32, with_alpha: bool) {
        let area = area.intersect(&self.bounds());
        let (horizontal, vertical) = (horizontal.abs(), vertical.abs());
        if area.is_empty() || (horizontal, vertical) == (0, 0) {
            return;
        }
        let source = self.clone();
        let columns = Rect {
            left: area.left - horizontal,
            right: area.right + horizontal,
            ..area
        }
        .intersect(&source.bounds());
        let columns = columns.left as usize..columns.right as usize;
        let first = area.left as usize - columns.start;
        let read = |pixel: u32| -> [u32; 4] {
            let [blue, green, red, alpha] = pixel.to_le_bytes().map(u32::from);
            if with_alpha {
                [blue * alpha, green * alpha, red * alpha, alpha]
            } else {
                [blue, green, red, alpha]
            }
        };
        self.for_each_row(area, |y, line| {
            // 行ごとに独立して計算できるよう、縦方向の合計は行の始めで求め直す。
            let mut sums = vec![[0u32; 4]; columns.len()];
            let range = (y - vertical).max(0)..(y + vertical + 1).min(source.height());
            let row_count = range.len() as u32;
            for from in range {
                for (sum, &pixel) in sums.iter_mut().zip(&source.row(from)[columns.clone()]) {
                    let pixel = read(pixel);
                    (0..4).for_each(|channel| sum[channel] += pixel[channel]);
                }
            }
            let mut total = [0u64; 4];
            let add = |total: &mut [u64; 4], sum: &[u32; 4]| {
                (0..4).for_each(|channel| total[channel] += u64::from(sum[channel]));
            };
            let reach = horizontal as usize;
            let (mut start, mut end) = (first.saturating_sub(reach), (first + reach + 1).min(sums.len()));
            sums[start..end].iter().for_each(|sum| add(&mut total, sum));
            for (index, pixel) in line.iter_mut().enumerate() {
                let center = first + index;
                while end < (center + reach + 1).min(sums.len()) {
                    add(&mut total, &sums[end]);
                    end += 1;
                }
                while start < center.saturating_sub(reach) {
                    (0..4).for_each(|channel| total[channel] -= u64::from(sums[start][channel]));
                    start += 1;
                }
                let count = u64::from(row_count) * (end - start) as u64;
                let divisor = if with_alpha { total[3].max(1) } else { count };
                let average = |channel: usize| (total[channel] / divisor) as u8;
                let alpha = (total[3] / count) as u8;
                *pixel = u32::from_le_bytes([average(0), average(1), average(2), alpha]);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blurs_the_edges_with_fewer_pixels() {
        let mut bitmap = Bitmap::from_pixels(3, 1, vec![0xff00_0000, 0xff00_0060, 0xff00_0090]);
        bitmap.box_blur(bitmap.bounds(), 1, 0, false);
        assert_eq!(bitmap.pixels(), [0xff00_0030, 0xff00_0050, 0xff00_0078]);
    }

    #[test]
    fn transparent_pixels_do_not_darken() {
        let mut bitmap = Bitmap::from_pixels(2, 1, vec![0xff00_00c8, 0]);
        bitmap.box_blur(bitmap.bounds(), 1, 0, true);
        assert_eq!(bitmap.pixels(), [0x7f00_00c8; 2]);
    }

    #[test]
    fn full_gamma_range_is_unchanged() {
        let mut bitmap = Bitmap::from_pixels(2, 1, vec![0xff12_3456, 0x0012_3456]);
        bitmap.adjust_gamma(
            bitmap.bounds(),
            [Gamma {
                gamma: 1.0,
                floor: 255,
                ceiling: 0,
            }; 3],
            false,
        );
        assert_eq!(bitmap.pixels(), [0xffed_cba9, 0x0012_3456]);
    }
}
