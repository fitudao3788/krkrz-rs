//! 値を 1 つずつ持つ平面。ぼかしや、端までの距離の計算に使う。

use rayon::prelude::*;

#[derive(Clone, Debug)]
pub struct Plane {
    pub width: usize,
    pub values: Vec<f32>,
}

/// ぼかす幅を、続けて掛ける 3 回の平均の半径に直す。
pub fn box_radii(sigma: f64) -> [f64; 3] {
    let variance = 12.0 * sigma * sigma;
    let mut narrow = (variance / 3.0 + 1.0).sqrt().floor() as i32;
    narrow -= 1 - narrow % 2;
    let width = f64::from(narrow);
    let count = (variance - 3.0 * width * width - 12.0 * width - 9.0) / (-4.0 * width - 4.0);
    let count = count.round() as usize;
    std::array::from_fn(|pass| {
        let width = if pass < count { narrow } else { narrow + 2 };
        f64::from((width - 1) / 2)
    })
}

/// 前後の平均で置き換える。`outside` は端の外の値で、なければ端の値が続くとみなす。
fn average(line: &mut [f32], radius: f64, outside: Option<f32>, spare: &mut Vec<f32>) {
    let count = line.len() as isize;
    if radius <= 0.0 || count <= 1 {
        return;
    }
    spare.clear();
    spare.extend_from_slice(line);
    let at = |index: isize| {
        let nearest = spare[index.clamp(0, count - 1) as usize];
        if (0..count).contains(&index) {
            nearest
        } else {
            outside.unwrap_or(nearest)
        }
    };
    let (whole, part) = (radius.floor() as isize, radius.fract() as f32);
    let scale = 1.0 / ((2 * whole + 1) as f32 + 2.0 * part);
    let mut sum: f32 = (-whole..=whole).map(at).sum();
    for (index, value) in (0..).zip(line) {
        let next = at(index + whole + 1);
        *value = (sum + part * (at(index - whole - 1) + next)) * scale;
        sum += next - at(index - whole);
    }
}

/// 端から遠くまでの距離の 2 乗を、1 列分求める。`line` は、他の向きだけで求めた値。
fn spread_distance(line: &mut [f32], spare: &mut Vec<f32>, hull: &mut Vec<(usize, f32)>) {
    spare.clear();
    spare.extend_from_slice(line);
    hull.clear();
    // 各点を頂点とする放物線のうち、いちばん下にあるものをつなぐ。
    for (place, height) in spare.iter().enumerate() {
        let square = |place: usize| (place * place) as f32;
        let start = loop {
            let Some(&(before, start)) = hull.last() else {
                break f32::NEG_INFINITY;
            };
            let crossing = ((height + square(place)) - (spare[before] + square(before)))
                / (2.0 * place as f32 - 2.0 * before as f32);
            if crossing > start || hull.len() == 1 {
                break crossing;
            }
            hull.pop();
        };
        hull.push((place, start));
    }
    let mut current = 0;
    for (place, value) in line.iter_mut().enumerate() {
        while hull
            .get(current + 1)
            .is_some_and(|(_, start)| *start < place as f32)
        {
            current += 1;
        }
        let nearest = hull[current].0;
        *value = (place.abs_diff(nearest) * place.abs_diff(nearest)) as f32 + spare[nearest];
    }
}

impl Plane {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            values: vec![0.0; width * height],
        }
    }

    pub fn height(&self) -> usize {
        self.values.len() / self.width.max(1)
    }

    /// 範囲の外は 0。
    pub fn at(&self, x: isize, y: isize) -> f32 {
        if x < 0 || y < 0 || x as usize >= self.width {
            return 0.0;
        }
        self.values
            .get(y as usize * self.width + x as usize)
            .copied()
            .unwrap_or(0.0)
    }

    /// 番号と値から、新しい値を求める。
    pub fn map(&self, change: impl Fn(usize, f32) -> f32 + Sync) -> Self {
        let values = self.values.par_iter().with_min_len(4096).enumerate();
        Self {
            width: self.width,
            values: values.map(|(index, value)| change(index, *value)).collect(),
        }
    }

    pub fn inverted(&self) -> Self {
        self.map(|_, value| 1.0 - value)
    }

    fn transposed(&self) -> Self {
        let height = self.height();
        let mut values = vec![0.0; self.values.len()];
        values
            .par_chunks_mut(height.max(1))
            .enumerate()
            .for_each(|(x, column)| {
                for (y, value) in column.iter_mut().enumerate() {
                    *value = self.values[y * self.width + x];
                }
            });
        Self {
            width: height,
            values,
        }
    }

    /// 縦と横の、それぞれの並びを処理する。
    fn each_line<S: Send>(
        &mut self,
        spare: impl Fn() -> S + Sync,
        change: impl Fn(&mut [f32], &mut S) + Sync,
    ) {
        if self.values.is_empty() {
            return;
        }
        for _ in 0..2 {
            let lines = self.values.par_chunks_mut(self.width);
            lines.for_each_init(&spare, |spare, line| change(line, spare));
            *self = self.transposed();
        }
    }

    pub fn blur(&mut self, radii: [f64; 3], outside: Option<f32>) {
        self.each_line(Vec::new, |line, spare| {
            for radius in radii {
                average(line, radius, outside, spare);
            }
        });
    }

    /// `threshold` 以上のところ (`from_inside` が偽なら、そうでないところ) までの距離。
    pub fn distance(&self, from_inside: bool, threshold: f32) -> Self {
        /// どこにもないときの値。
        const FAR: f32 = 1e20;
        let mut distance = self.map(|_, value| {
            if (value >= threshold) == from_inside {
                0.0
            } else {
                FAR
            }
        });
        distance.each_line(
            || (Vec::new(), Vec::new()),
            |line, (spare, hull)| spread_distance(line, spare, hull),
        );
        distance.map(|_, square| square.sqrt())
    }

    pub fn shifted(&self, x: f64, y: f64, outside: f32) -> Self {
        let (x, y) = (x.round() as isize, y.round() as isize);
        let (width, height) = (self.width as isize, self.height() as isize);
        self.map(|index, _| {
            let from = (index as isize % width - x, index as isize / width - y);
            let is_inside = (0..width).contains(&from.0) && (0..height).contains(&from.1);
            if is_inside {
                self.at(from.0, from.1)
            } else {
                outside
            }
        })
    }

    /// `spread` の割合だけ太らせ、残りをぼかす。
    pub fn spread(&self, spread: f64, size: f64, outside: f32) -> Self {
        let spread = spread.clamp(0.0, 1.0);
        let grown = size * spread;
        let mut result = if grown > 0.0 {
            let distance = self.distance(true, 0.5);
            self.map(|index, value| {
                let near = grown + 1.0 - f64::from(distance.values[index]);
                value.max((near as f32).clamp(0.0, 1.0))
            })
        } else {
            self.clone()
        };
        let radius = (size * (1.0 - spread) * 0.423 - 0.72).max(0.0);
        result.blur([radius; 3], Some(outside));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_distances() {
        let mut plane = Plane::new(5, 3);
        plane.values[5] = 1.0;
        let distance = plane.distance(true, 0.5);
        assert_eq!(distance.values[5..10], [0.0, 1.0, 2.0, 3.0, 4.0]);
        assert_eq!(distance.values[1], 2f32.sqrt());
        assert_eq!(plane.distance(false, 0.5).values[4..7], [0.0, 1.0, 0.0]);
    }

    #[test]
    fn keeps_the_total_when_blurring() {
        let mut plane = Plane::new(41, 41);
        plane.values[41 * 20 + 20] = 1.0;
        plane.blur(box_radii(3.0), Some(0.0));
        assert!((plane.values.iter().sum::<f32>() - 1.0).abs() < 1e-4);
        let spread: f32 = (0..41)
            .map(|x| (x as f32 - 20.0).powi(2) * (0..41).map(|y| plane.at(x, y)).sum::<f32>())
            .sum();
        assert!((spread.sqrt() - 3.0).abs() < 0.2, "{spread}");
        let mut line = [1.0, 2.0, 3.0];
        average(&mut line, 1.0, None, &mut Vec::new());
        assert_eq!(line.map(|value| (value * 3.0).round()), [4.0, 6.0, 8.0]);
    }
}
