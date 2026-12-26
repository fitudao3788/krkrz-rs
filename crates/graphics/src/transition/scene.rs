//! 画素ごとに色を決める切り替え効果の土台。

use super::{AlphaKind, Renderer, mix_alpha};
use crate::{
    Bitmap, Rect,
    blend::{mix, mix_all},
    tables::OPACITY,
};

/// 画素の位置から、その色を求める処理。
pub type Shader<'a> = Box<dyn Fn(i32, i32) -> u32 + Sync + 'a>;

/// 切り替える 2 つの画像と、その混ぜ方。
#[derive(Clone, Copy)]
pub struct Images<'a> {
    pub before: &'a Bitmap,
    pub after: &'a Bitmap,
    pub alpha: AlphaKind,
}

impl Images<'_> {
    pub fn size(&self) -> (i32, i32) {
        (self.before.width(), self.before.height())
    }

    /// `ratio` (0〜255) の割合で `after` を混ぜる。
    pub fn mix(&self, before: u32, after: u32, ratio: u32) -> u32 {
        match self.alpha {
            AlphaKind::Opaque => mix(before, after, ratio) | 0xff00_0000,
            AlphaKind::Alpha => mix_alpha(before, after, ratio + (ratio >> 7), &OPACITY.ratio),
            AlphaKind::AddAlpha => mix_all(before, after, ratio),
        }
    }

    /// 同じ位置の 2 つの画素を混ぜる。画像の外は、端の色とする。
    pub fn mixed_at(&self, x: i32, y: i32, ratio: u32) -> u32 {
        self.mix(clamped(self.before, x, y), clamped(self.after, x, y), ratio)
    }
}

pub fn pixel(image: &Bitmap, x: i32, y: i32) -> Option<u32> {
    let is_inside = x >= 0 && y >= 0 && x < image.width() && y < image.height();
    is_inside.then(|| image.row(y)[x as usize])
}

pub fn clamped(image: &Bitmap, x: i32, y: i32) -> u32 {
    image.row(y.clamp(0, image.height() - 1))[x.clamp(0, image.width() - 1) as usize]
}

/// 切り替えの進み具合。単位はミリ秒。
#[derive(Clone, Copy)]
pub struct Moment {
    pub elapsed: u64,
    pub duration: u64,
}

impl Moment {
    /// 0 から 1 までの割合。
    pub fn progress(self) -> f64 {
        self.elapsed as f64 / self.duration as f64
    }

    /// 0 から `range` までの割合。端数は捨てる。
    pub fn scaled(self, range: i32) -> i32 {
        (self.elapsed as i64 * i64::from(range) / self.duration as i64) as i32
    }

    /// 0 から `range` まで、始めは遅く、だんだん速く進む量。
    pub fn powered(self, range: i32, power: u32) -> i32 {
        let ratio = |time: u64| u128::from(time).pow(power);
        (range as u128 * ratio(self.elapsed) / ratio(self.duration)) as i32
    }

    /// 0 から 255 までの割合。
    pub fn ratio(self) -> u32 {
        self.scaled(255) as u32
    }

    /// 半分までは 1 へ増え、そのあと 0 へ減る量。
    pub fn peak(self) -> f64 {
        let half = self.duration / 2;
        let distance = if self.elapsed >= half {
            self.duration - self.elapsed
        } else {
            self.elapsed
        };
        distance as f64 / half as f64
    }
}

pub trait Scene: Send + Sync {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a>;
}

impl<T: Scene + ?Sized> Scene for Box<T> {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        (**self).shader(images, moment)
    }
}

pub struct Animated<T> {
    pub scene: T,
    pub alpha: AlphaKind,
    /// ミリ秒。
    pub duration: u64,
}

impl<T: Scene> Renderer for Animated<T> {
    fn duration(&self) -> u64 {
        self.duration
    }

    fn render(&self, before: &Bitmap, after: &Bitmap, area: Rect, elapsed: u64) -> Bitmap {
        if elapsed >= self.duration {
            return after.crop(area);
        }
        let mut dest = before.crop(area);
        let inside = area.intersect(&before.bounds()).intersect(&after.bounds());
        let images = Images {
            before,
            after,
            alpha: self.alpha,
        };
        let moment = Moment {
            elapsed,
            duration: self.duration,
        };
        let shader = self.scene.shader(images, moment);
        dest.for_each_row(inside.offset(-area.left, -area.top), |y, line| {
            for (x, pixel) in line.iter_mut().enumerate() {
                *pixel = shader(inside.left + x as i32, y + area.top);
            }
        });
        dest
    }
}
