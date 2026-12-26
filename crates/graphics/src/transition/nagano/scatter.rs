//! 画素を散らす効果。

use std::f64::consts::TAU;

use super::{Images, Moment, Scene, Shader, clamped, pixel};
use crate::{Bitmap, blend::mix_all};

/// 時刻と、ルール画像の値の上限。
const LAST: i32 = 255;

/// 画素の動き方。
#[derive(Clone, Copy)]
pub struct Motion {
    pub speed: f64,
    pub accel: f64,
    /// 始めに跳ね返る時間。0〜127。
    pub bound: i32,
}

impl Motion {
    fn is_still(self) -> bool {
        self.speed == 0.0 && self.accel == 0.0
    }

    /// 時刻ごとの、動く距離。
    fn distances(self) -> Vec<i32> {
        let rest = LAST - self.bound;
        let bounce = -self.accel * f64::from(LAST) * f64::from(self.bound) / f64::from(rest) / 2.0;
        (0..=LAST)
            .map(|time| {
                let (since, speed) = if time < self.bound {
                    (time, bounce)
                } else {
                    (time - self.bound, self.speed)
                };
                let time = f64::from(since * LAST / rest);
                (self.accel * time * time / 2.0 + speed * time) as i32
            })
            .collect()
    }
}

/// ルール画像の色に従って、画素を飛ばす。
pub struct Scatter {
    /// 青は向き、緑は速さ、赤は動き始める時刻。
    pub rule: Bitmap,
    /// 切り替え前と後の画像の動き方。
    pub motions: [Motion; 2],
}

/// 色相を向き、彩度を速さ、暗さを時刻とするルール画像の色を、`Scatter` の形に直す。
pub fn rule_from_hue(color: u32) -> u32 {
    let [blue, green, red, alpha] = color.to_le_bytes().map(i32::from);
    let largest = red.max(green).max(blue);
    let range = largest - red.min(green).min(blue);
    // 原作と同じく、60 度ごとの角度に丸める。
    let sector = match range {
        0 => 0,
        _ if green == largest => (blue - red) / range + 2,
        _ if blue == largest => (red - green) / range + 4,
        _ if green < blue => (green - blue) / range + 6,
        _ => (green - blue) / range,
    };
    let direction = sector * 60 * LAST / 360;
    let speed = if largest > 0 && range == largest { LAST } else { 0 };
    u32::from_le_bytes([direction, speed, LAST - largest, alpha].map(|part| part as u8))
}

impl Scatter {
    /// `image` の画素を動かして `dest` に描く。
    fn draw(&self, dest: &mut Bitmap, image: &Bitmap, motion: Motion, time: i32) {
        let distances = motion.distances();
        let directions: Vec<(i32, i32)> = (0..=LAST)
            .map(|direction| {
                let (sine, cosine) = (f64::from(direction) * TAU / f64::from(LAST)).sin_cos();
                ((cosine * 1024.0) as i32, (sine * 1024.0) as i32)
            })
            .collect();
        for y in 0..image.height() {
            for x in 0..image.width() {
                let [direction, speed, start, _] = clamped(&self.rule, x, y).to_le_bytes();
                let color = clamped(image, x, y);
                let start = i32::from(start);
                if time < start {
                    dest.set(x, y, color);
                    continue;
                }
                let (across, down) = directions[usize::from(direction)];
                let distance = i32::from(speed).wrapping_mul(distances[(time - start) as usize]);
                // 遠くへ飛ぶ画素は、原作と同じく桁があふれて戻ってくる。
                let moved = |part: i32| part.wrapping_mul(distance) >> 19;
                let place = (x + moved(across), y + moved(down));
                if let Some(under) = pixel(dest, place.0, place.1) {
                    let hidden = (time - start) * LAST / (LAST + 1 - start);
                    dest.set(place.0, place.1, mix_all(color, under, hidden as u32));
                }
            }
        }
    }
}

impl Scene for Scatter {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let time = moment.ratio() as i32;
        let [leaving, arriving] = self.motions;
        let mut picture = if arriving.is_still() {
            images.after.clone()
        } else if leaving.is_still() {
            images.before.clone()
        } else {
            Bitmap::new(images.before.width(), images.before.height(), 0)
        };
        if arriving.is_still() || !leaving.is_still() {
            self.draw(&mut picture, images.before, leaving, time);
        }
        if !arriving.is_still() {
            self.draw(&mut picture, images.after, arriving, LAST - time);
        }
        Box::new(move |x, y| clamped(&picture, x, y))
    }
}
