//! 2 つの画像を混ぜながら切り替える効果。

use super::{Images, Moment, Scene, Shader, clamped, pixel};
use crate::{Bitmap, blend::mix_all};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Blur {
    /// 周りの画素の平均をとる。
    Average,
    /// 離れた画素の間を、直線で補う。
    Linear,
}

impl Blur {
    fn apply(self, image: &Bitmap, (across, down): (i32, i32)) -> Bitmap {
        if (across, down) == (0, 0) {
            return image.clone();
        }
        match self {
            Self::Average => {
                let mut image = image.clone();
                image.box_blur(image.bounds(), across, down, false);
                image
            }
            Self::Linear => joined(image, across as usize * 2 + 1, down * 2 + 1),
        }
    }
}

/// `across` 列と `down` 行ごとの画素の間を、直線で補う。端の余りは、最後の画素の色とする。
fn joined(image: &Bitmap, across: usize, down: i32) -> Bitmap {
    let (width, height) = (image.width(), image.height());
    let ratio = |step: usize, distance: usize| (step * 255 / distance) as u32;
    let join_line = |from: &[u32], line: &mut [u32]| {
        let mut start = 0;
        while start + across < from.len() {
            let (first, last) = (from[start], from[start + across]);
            for step in 0..across - 1 {
                line[start + step] = mix_all(first, last, ratio(step, across));
            }
            line[start + across - 1] = last;
            start += across;
        }
        line[start..].fill(from[start]);
    };
    let mut lines = Bitmap::new(width, (height - 1) / down + 1, 0);
    lines.for_each_row(lines.bounds(), |index, line| {
        join_line(image.row(index * down), line)
    });
    let mut result = Bitmap::new(width, height, 0);
    result.for_each_row(result.bounds(), |y, line| {
        let (index, step) = (y / down, y % down);
        let first = lines.row(index);
        // 次の行がないか、ちょうど画像の下端に当たるときは、補わない。
        if (index + 1) * down >= height {
            line.copy_from_slice(first);
            return;
        }
        let ratio = ratio(step as usize, down as usize);
        for ((pixel, first), last) in line.iter_mut().zip(first).zip(lines.row(index + 1)) {
            *pixel = mix_all(*first, *last, ratio);
        }
    });
    result
}

/// 四捨五入に近い端数の扱い。
const ROUNDING: f64 = 0.45;

/// ぼかしながらのクロスフェード。
pub struct BlurFade {
    pub blur: Blur,
    pub exponent: f64,
    /// 切り替え前と後の画像の、縦横のぼかす幅。
    pub widths: [(i32, i32); 2],
}

impl Scene for BlurFade {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let progress = (f64::from(moment.scaled(10000)) / 10000.0).powf(self.exponent);
        let (width, height) = images.size();
        let blurred = |image: &Bitmap, (across, down): (i32, i32), strength: f64| {
            // 画像の半分以上の幅では、ぼかさない。
            let scaled = |blur: i32, length: i32| {
                let blur = if blur < length / 2 { blur.max(0) } else { 0 };
                (f64::from(blur) * strength + ROUNDING) as i32
            };
            self.blur
                .apply(image, (scaled(across, width), scaled(down, height)))
        };
        let before = blurred(images.before, self.widths[0], progress);
        let after = blurred(images.after, self.widths[1], 1.0 - progress);
        let ratio = (progress * 255.0 + ROUNDING) as u32;
        Box::new(move |x, y| mix_all(clamped(&before, x, y), clamped(&after, x, y), ratio))
    }
}

/// 1 行ごとに、左右交互にすべらせる。
pub struct ScanLine;

impl Scene for ScanLine {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let width = images.size().0;
        let moved = moment.scaled(width);
        Box::new(move |x, y| {
            let source = if y % 2 == 0 { x - moved } else { x + moved };
            pixel(images.before, source, y)
                .unwrap_or_else(|| clamped(images.after, source.rem_euclid(width), y))
        })
    }
}

/// 拡大しながら切り替える。
pub struct ZoomFade {
    /// 切り替え前の画像の終わりと、切り替え後の画像の始まりの倍率。
    pub zooms: [f64; 2],
}

impl Scene for ZoomFade {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let (width, height) = images.size();
        const ONE: f64 = 1024.0;
        let center = (width / 2, height / 2);
        let ratio = moment.ratio();
        let phase = f64::from(ratio);
        let scales = [
            1.0 / ((self.zooms[0] - 1.0) * phase / 255.0 + 1.0),
            1.0 / (self.zooms[1] - (self.zooms[1] - 1.0) * phase / 255.0),
        ];
        Box::new(move |x, y| {
            let [before, after] =
                [(images.before, scales[0]), (images.after, scales[1])].map(|(image, scale)| {
                    let step = (scale * ONE) as i32;
                    let start =
                        |center: i32| (f64::from(center) * (1.0 - scale) * ONE + ONE / 2.0 + 0.5) as i32;
                    let place = |position: i32, center: i32| (start(center) + step * position) >> 10;
                    clamped(image, place(x, center.0), place(y, center.1))
                });
            fade(before, after, [ratio; 4])
        })
    }
}

/// 色の成分ごとに、違う時刻で切り替える。
pub struct RgbFade {
    /// 青、緑、赤、不透明度の遅れ。0〜255。
    pub delays: [i32; 4],
}

impl Scene for RgbFade {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let duration = moment.duration as i64;
        let scaled = |delay: i32| i64::from(delay) * duration / 255;
        let latest = self.delays.into_iter().max().unwrap_or(0);
        let own_duration = scaled(255 - latest).max(1);
        let ratios = self
            .delays
            .map(|delay| ((moment.elapsed as i64 - scaled(delay)) * 255 / own_duration).clamp(0, 255) as u32);
        Box::new(move |x, y| fade(clamped(images.before, x, y), clamped(images.after, x, y), ratios))
    }
}

/// 成分ごとの割合で混ぜる。片方が透明なら、もう片方の色を保つ。
fn fade(before: u32, after: u32, ratios: [u32; 4]) -> u32 {
    let (before, after) = match (before >> 24, after >> 24) {
        (_, 0) => (before, before & 0x00ff_ffff),
        (0, _) => (after & 0x00ff_ffff, after),
        _ => (before, after),
    };
    let (before, after) = (before.to_le_bytes(), after.to_le_bytes());
    u32::from_le_bytes(std::array::from_fn(|index| {
        let (before, after) = (i32::from(before[index]), i32::from(after[index]));
        (before + (((after - before) * ratios[index] as i32) >> 8)) as u8
    }))
}
