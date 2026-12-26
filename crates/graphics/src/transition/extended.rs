//! `extrans.dll` の切り替え効果。計算の仕方は、吉里吉里の配布物に含まれる実装に基づく。

use std::{
    f64::consts::{FRAC_PI_2, PI, TAU},
    sync::LazyLock,
};

use super::{
    scene::{Images, Moment, Scene, Shader, clamped, pixel},
    sheet::Sheet,
};
use crate::blend::{mix, mix_all};

/// 元の実装が使っている円周率。
const ROUGH_PI: f64 = 3.14159265368979;

/// `accel` が正なら後半で速く、負なら前半で速く進む割合。
fn eased(progress: f32, accel: f64) -> f32 {
    let power = |value: f32, accel: f64| f64::from(value).powf(accel) as f32;
    if accel < 0.0 {
        1.0 - power(1.0 - progress, -accel)
    } else if accel > 0.0 {
        power(progress, accel)
    } else {
        progress
    }
}

/// どの時期に波が細かくなるか。
#[derive(Clone, Copy)]
pub enum Dense {
    Middle,
    Start,
    End,
}

/// 横にずらした波。
pub struct Wave {
    pub height: i32,
    pub frequency: f64,
    pub backgrounds: [u32; 2],
    pub dense: Dense,
}

impl Scene for Wave {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let (width, height) = images.size();
        let strength = (FRAC_PI_2 * moment.peak()).sin();
        let amplitude = f64::from((strength * f64::from(self.height)) as i32);
        let frequency = self.frequency
            * match self.dense {
                Dense::Middle => strength,
                Dense::Start => 1.0 - moment.progress(),
                Dense::End => moment.progress(),
            };
        let start = -frequency * f64::from(height / 2);
        let ratio = moment.ratio();
        let background = mix_all(self.backgrounds[0], self.backgrounds[1], ratio);
        Box::new(move |x, y| {
            let source = x - ((f64::from(y) * frequency + start).sin() * amplitude) as i32;
            if (0..width).contains(&source) {
                images.mixed_at(source, y, ratio)
            } else {
                background
            }
        })
    }
}

pub struct Mosaic {
    pub largest: i32,
}

impl Scene for Mosaic {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let size = (f64::from(self.largest - 2) * moment.peak()) as i32 + 2;
        let size = size.max(1);
        let offset = |length: i32| {
            let offset = (length - size) / 2 - length / 2 / size * size;
            if offset > 0 { offset - size } else { offset }
        };
        let (width, height) = images.size();
        let (left, top) = (offset(width), offset(height));
        let ratio = moment.ratio();
        Box::new(move |x, y| {
            let center = |position: i32, offset: i32| (position - offset) / size * size + offset + size / 2;
            images.mixed_at(center(x, left), center(y, top), ratio)
        })
    }
}

/// 小さな正方形ごとに、左下から順に裏返す。
pub struct Turn {
    pub background: u32,
}

/// 裏返る途中の正方形の 1 行分。`source` と `step` は 16 ビットの小数部を持つ。
#[derive(Clone, Copy)]
struct TurnLine {
    left: i32,
    right: i32,
    source: (i32, i32),
    step: (i32, i32),
}

/// 進み方ごとの、正方形の全部の行。
static TURN_LINES: LazyLock<Vec<Vec<TurnLine>>> = LazyLock::new(|| {
    (0..Turn::SIZE)
        .map(|phase| (0..Turn::SIZE).map(|y| Turn::line(phase, y)).collect())
        .collect()
});

impl Turn {
    const SIZE: i32 = 64;
    const LAST: i32 = Self::SIZE - 1;
    /// 隣の正方形との、進み方の差。
    const DELAY: i32 = 2;

    /// 裏返る途中の正方形の、左下の角の位置。
    fn corner(phase: i32) -> (i32, i32) {
        let bulge = |moved: i32| ((f64::from(moved) * PI / 64.0).sin() * 4.0) as i32;
        if phase < 32 {
            let moved = phase * phase / 31;
            (moved - bulge(moved), Self::LAST - moved - bulge(moved))
        } else {
            let rest = (Self::LAST - phase) * (Self::LAST - phase) / 31;
            (rest + bulge(rest), Self::LAST - rest + bulge(rest))
        }
    }

    /// 左上と右下の角は動かず、左下と右上の角が入れ替わるように動く。
    fn line(phase: i32, y: i32) -> TurnLine {
        let last = Self::LAST;
        // 左上から `corner` を通って右下へ至る辺の、位置と、通り過ぎた割合。
        let edge = |corner: (i32, i32)| {
            if y <= corner.1 {
                // 角が一番上にあれば、すでに通り過ぎている。
                let (moved, height) = if corner.1 == 0 { (1, 1) } else { (y, corner.1) };
                (corner.0 * moved / height, last * moved / height, true)
            } else {
                let (moved, height) = (y - corner.1, last - corner.1);
                (
                    corner.0 + (last - corner.0) * moved / height,
                    last * moved / height,
                    false,
                )
            }
        };
        let corner = Self::corner(phase);
        let (left, along, is_first) = edge(corner);
        let source = if is_first { (0, along) } else { (along, last) };
        let (right, along, is_first) = edge((last - corner.0, last - corner.1));
        let end = if is_first { (along, 0) } else { (last, along) };
        let right = right.max(left);
        let step = |from: i32, to: i32| {
            if right == left {
                0
            } else {
                (f64::from(to - from) / f64::from(right - left) * 65536.0) as i32
            }
        };
        TurnLine {
            left,
            right,
            source: (source.0 << 16, source.1 << 16),
            step: (step(source.0, end.0), step(source.1, end.1)),
        }
    }

    /// 光って見える強さ。
    fn gloss(phase: i32) -> u32 {
        const LEVELS: [u32; 9] = [16, 48, 80, 128, 192, 128, 80, 48, 16];
        usize::try_from(phase - 4)
            .ok()
            .and_then(|index| LEVELS.get(index))
            .copied()
            .unwrap_or(0)
    }
}

impl Scene for Turn {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let (width, height) = images.size();
        let count = |length: i32| (length - 1) / Self::SIZE + 1;
        let phase = moment.scaled(Self::SIZE + (count(width) + count(height)) * Self::DELAY)
            - count(height) * Self::DELAY;
        let lines = &*TURN_LINES;
        Box::new(move |x, y| {
            let (column, row) = (x / Self::SIZE, y / Self::SIZE);
            let phase = (phase - (column - row) * Self::DELAY).clamp(0, Self::LAST);
            if phase == 0 {
                return clamped(images.before, x, y);
            }
            if phase == Self::LAST {
                return clamped(images.after, x, y);
            }
            let line = lines[phase as usize][(y % Self::SIZE) as usize];
            let inner = x % Self::SIZE;
            if !(line.left..=line.right).contains(&inner) {
                return self.background;
            }
            let read = |source: i32, step: i32| (source + step * (inner - line.left)) >> 16;
            let image = if phase < 32 { images.before } else { images.after };
            let found = pixel(
                image,
                column * Self::SIZE + read(line.source.0, line.step.0),
                row * Self::SIZE + read(line.source.1, line.step.1),
            );
            found.map_or(self.background, |color| match Self::gloss(phase) {
                0 => color,
                gloss => mix(color, 0x00ff_ffff, gloss) | color & 0xff00_0000,
            })
        })
    }
}

/// 片方の画像を、回しながら拡大か縮小する。
pub struct RotateZoom {
    /// 始めと終わりの倍率。
    pub zoom: [f64; 2],
    pub accel: f64,
    /// 回る回数。
    pub twist: f64,
    pub twist_accel: f64,
    /// 回る中心。なければ画像の中央。
    pub center: (Option<i32>, Option<i32>),
    /// 切り替え前の画像が動く。
    pub moves_before: bool,
}

impl Scene for RotateZoom {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let (width, height) = images.size();
        let progress = moment.progress() as f32;
        let moved = eased(progress, self.accel);
        let middle = (width / 2, height / 2);
        let center = |middle: i32, center: Option<i32>| {
            let center = center.unwrap_or(middle);
            ((middle - center) as f32 * moved + center as f32) as i32
        };
        let (center_x, center_y) = (center(middle.0, self.center.0), center(middle.1, self.center.1));
        let turned = eased(progress, self.twist_accel);
        let angle = (2.0 * ROUGH_PI * self.twist * f64::from(turned)) as f32;
        let zoom = (self.zoom[1] - self.zoom[0]) * f64::from(moved) + self.zoom[0];
        let (sine, cosine) = f64::from(angle).sin_cos();
        let (sine, cosine) = (sine * zoom, cosine * zoom);
        let place = |x: i32, y: i32| {
            let (x, y) = (f64::from(x - center_x), f64::from(y - center_y));
            (
                (x * cosine + y * sine + f64::from(middle.0)) as i32,
                (x * -sine + y * cosine + f64::from(middle.1)) as i32,
            )
        };
        let corners = [place(0, 0), place(width - 1, 0), place(0, height - 1)];
        let (moving, still) = if self.moves_before {
            (images.before, images.after)
        } else {
            (images.after, images.before)
        };
        let sheet = Sheet::new(moving, corners);
        Box::new(move |x, y| sheet.pixel(x, y).unwrap_or_else(|| clamped(still, x, y)))
    }
}

/// 2 つの画像が、回りながら前後を入れ替える。
pub struct RotateSwap {
    pub background: u32,
    /// 回る回数。
    pub twist: f64,
}

impl RotateSwap {
    fn corners(
        &self,
        (width, height): (i32, i32),
        center: (i32, i32),
        turned: f32,
        zoom: f32,
    ) -> [(i32, i32); 3] {
        let twist = (self.twist * ROUGH_PI * 2.0) as f32;
        let angle = f64::from(turned * twist);
        let zoom = f64::from(zoom);
        let part = |value: f64| f64::from((value * zoom) as f32);
        let (sine, cosine) = (part(angle.sin()), part(angle.cos()));
        let place = |x: i32, y: i32| {
            let (x, y) = (f64::from(x - width / 2), f64::from(y - height / 2));
            (
                (x * cosine + y * sine + f64::from(center.0)) as i32,
                ((x * -sine + y * cosine) * zoom + f64::from(center.1)) as i32,
            )
        };
        [place(0, 0), place(width - 1, 0), place(0, height - 1)]
    }
}

impl Scene for RotateSwap {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let size = images.size();
        let progress = moment.progress() as f32;
        let (half_x, half_y) = (size.0 / 2, size.1 / 2);
        let swing = |moved: f32| (f64::from(moved) * ROUGH_PI).sin() * f64::from(half_x) * 1.5;
        let line = |from: i32, to: i32, moved: f32| f64::from(to - from) * f64::from(moved) + f64::from(from);
        let before = {
            let moved = progress * progress;
            let center = (
                (line(half_x, 0, moved) + swing(moved)) as i32,
                line(half_y, 0, moved) as i32,
            );
            Sheet::new(images.before, self.corners(size, center, moved, 1.0 - moved))
        };
        let after = {
            let rest = 1.0 - progress;
            let moved = 1.0 - rest * rest;
            let center = (
                (line(size.0 - 1, half_x, moved) - swing(moved)) as i32,
                line(size.1 - 1, half_y, moved) as i32,
            );
            Sheet::new(images.after, self.corners(size, center, moved - 1.0, moved))
        };
        let [front, back] = if moment.elapsed >= moment.duration / 2 {
            [after, before]
        } else {
            [before, after]
        };
        Box::new(move |x, y| {
            front
                .pixel(x, y)
                .or_else(|| back.pixel(x, y))
                .unwrap_or(self.background)
        })
    }
}

/// 波紋。
pub struct Ripple {
    pub center: (Option<i32>, Option<i32>),
    /// 波の長さ。
    pub width: i32,
    pub roundness: f64,
    /// 1 秒あたりに進む角度。
    pub speed: f64,
    pub drift: i32,
}

/// 画像の外を、折り返した位置に直す。
fn reflected(position: i32, length: i32) -> i32 {
    let position = position.abs();
    if position >= length {
        (2 * length - 1 - position).max(0)
    } else {
        position
    }
}

impl Ripple {
    /// 四半円を分ける向きの数。
    const DIRECTIONS: usize = 32;
    /// 揺れの幅の 1 画素を分ける数。
    const DRIFT_STEPS: i32 = 4;

    /// 波の中の位置と向きごとの、縦横のずれ。
    fn drifts(&self, drift: i32) -> Vec<[(i32, i32); Self::DIRECTIONS]> {
        let fixed = |value: f64| (value * 2048.0 + 0.5) as i32;
        let directions: [(i32, i32); Self::DIRECTIONS] = std::array::from_fn(|index| {
            let angle = FRAC_PI_2 * (1.0 - (index as f64 + 0.5) / Self::DIRECTIONS as f64);
            (fixed(angle.cos()), fixed(angle.sin()))
        });
        let drift = (drift << 10) / Self::DRIFT_STEPS;
        (0..self.width)
            .map(|position| {
                let angle = f64::from(position) / f64::from(self.width) * -TAU;
                let form = (angle.sin() + (angle * 2.0 - 2.0).sin() * 0.2) / 1.19;
                let moved = (fixed((form * form).min(1.0)) * drift) >> 10;
                directions
                    .map(|(across, down)| (((across * moved) >> 11) >> 11, ((down * moved) >> 11) >> 11))
            })
            .collect()
    }
}

impl Scene for Ripple {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let (width, height) = images.size();
        let (center_x, center_y) = (
            self.center.0.unwrap_or(width / 2),
            self.center.1.unwrap_or(height / 2),
        );
        let length = self.width;
        let moved = self.speed / TAU / 1000.0 * moment.elapsed as f64 * f64::from(length);
        let phase = length - (moved as i32 % length).max(0) - 1;
        let largest = self.drift * Self::DRIFT_STEPS;
        let drift = ((PI * moment.progress()).sin() * f64::from(largest)) as i32;
        let drifts = self.drifts(drift.min(largest - 1).max(0));
        let ratio = moment.ratio();
        Box::new(move |x, y| {
            // 中心からの隔たりは四半円分だけを考え、向きはあとで直す。
            let part = |position: i32, center: i32| {
                if position < center {
                    (center - position - 1, -1)
                } else {
                    (position - center, 1)
                }
            };
            let ((across, right), (down, below)) = (part(x, center_x), part(y, center_y));
            let across = f64::from(across) + 0.5;
            let down = (f64::from(down) + 0.5) * self.roundness;
            let direction = ((across / down).atan() / FRAC_PI_2 * Self::DIRECTIONS as f64) as usize;
            let distance = across.hypot(down) as i32;
            let position = (distance % length + phase) % length;
            let (across, down) = drifts[position as usize][direction.min(Self::DIRECTIONS - 1)];
            images.mixed_at(
                reflected(x - right * across, width),
                reflected(y - below * down, height),
                ratio,
            )
        })
    }
}
