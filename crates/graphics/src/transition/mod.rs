//! 画面の切り替え効果。

pub mod extended;
pub mod nagano;
pub mod scene;
mod sheet;

use crate::{
    Bitmap, Mask, Rect,
    blend::{mix, mix_all},
    tables::OPACITY,
};

/// 切り替える画像が持つ不透明度の扱い。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlphaKind {
    Opaque,
    Alpha,
    AddAlpha,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Top,
    Right,
    Bottom,
}

/// 動かずに残る側の画像。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stay {
    Neither,
    /// 切り替え後の画像だけが動く。
    Before,
    /// 切り替え前の画像だけが動く。
    After,
}

pub enum Effect {
    CrossFade,
    /// 暗い所から順に切り替える。
    Universal {
        rule: Mask,
        vague: i32,
    },
    Scroll {
        from: Side,
        stay: Stay,
    },
}

pub struct Transition {
    pub effect: Effect,
    pub alpha: AlphaKind,
    /// ミリ秒。
    pub duration: u64,
}

/// 時間とともに、ある画像から別の画像へ切り替える処理。
pub trait Renderer {
    /// 終わるまでのミリ秒。
    fn duration(&self) -> u64;
    fn is_finished(&self, elapsed: u64) -> bool {
        elapsed >= self.duration()
    }
    /// 切り替え始めてから `elapsed` ミリ秒後の、`area` の部分の画像。
    fn render(&self, before: &Bitmap, after: &Bitmap, area: Rect, elapsed: u64) -> Bitmap;
}

/// 不透明度も含めて `ratio` (0〜256) の割合で混ぜる。
#[inline(always)]
fn mix_alpha(before: u32, after: u32, ratio: u32, table: &[u8; 0x10000]) -> u32 {
    let (before_alpha, after_alpha) = (before >> 24, after >> 24);
    let index = ((after_alpha * ratio) & 0xff00) + ((before_alpha * (256 - ratio)) >> 8);
    let color = mix(before, after, u32::from(table[index as usize & 0xffff]));
    let alpha =
        before_alpha.wrapping_add(after_alpha.wrapping_sub(before_alpha).wrapping_mul(ratio) >> 8) & 0xff;
    color | alpha << 24
}

/// 1 行分を `phase` (0〜255) の割合で混ぜる。
pub fn cross_fade_row(dest: &mut [u32], after: &[u32], alpha: AlphaKind, phase: u32) {
    let pairs = dest.iter_mut().zip(after);
    match alpha {
        AlphaKind::Opaque => pairs.for_each(|(dest, after)| *dest = mix(*dest, *after, phase) | 0xff00_0000),
        AlphaKind::Alpha => {
            let (ratio, table) = (phase + (phase >> 7), &*OPACITY.ratio);
            pairs.for_each(|(dest, after)| *dest = mix_alpha(*dest, *after, ratio, table))
        }
        AlphaKind::AddAlpha => pairs.for_each(|(dest, after)| *dest = mix_all(*dest, *after, phase)),
    }
}

impl Transition {
    fn last_phase(&self, size: (i32, i32)) -> i32 {
        match &self.effect {
            Effect::CrossFade => 255,
            Effect::Universal { vague, .. } => 255 + vague,
            Effect::Scroll {
                from: Side::Left | Side::Right,
                ..
            } => size.0,
            Effect::Scroll { .. } => size.1,
        }
    }

    fn cross_fade(&self, dest: &mut Bitmap, after: &Bitmap, area: Rect, phase: u32) {
        let alpha = self.alpha;
        dest.combine(0, 0, after, area, |dest, after| {
            cross_fade_row(dest, after, alpha, phase);
        });
    }

    fn universal(&self, dest: &mut Bitmap, after: &Bitmap, area: Rect, rule: &Mask, phase: i32, vague: i32) {
        let start = phase - vague;
        let levels: [u32; 256] = std::array::from_fn(|value| match value as i32 {
            value if value < start => 256,
            value if value >= phase => 0,
            value => {
                let level = (255 - (value - start) * 255 / vague.max(1)).clamp(0, 255) as u32;
                level + (level >> 7)
            }
        });
        let table = &*OPACITY.ratio;
        let alpha = self.alpha;
        let bounds = dest.bounds();
        dest.for_each_row(bounds, |y, line| {
            let y = y + area.top;
            if y >= rule.height() || y >= after.height() {
                return;
            }
            let columns = area.left as usize..area.right as usize;
            let after = &after.row(y)[columns.start.min(after.width() as usize)..];
            let rule = &rule.row(y)[columns.start.min(rule.width() as usize)..];
            for ((dest, &after), &rule) in line.iter_mut().zip(after).zip(rule) {
                let level = levels[usize::from(rule)];
                *dest = match level {
                    0 => *dest,
                    256 => after,
                    _ => match alpha {
                        AlphaKind::Opaque => mix(*dest, after, level) | 0xff00_0000,
                        AlphaKind::Alpha => mix_alpha(*dest, after, level, table),
                        AlphaKind::AddAlpha => mix_all(*dest, after, level),
                    },
                };
            }
        });
    }
}

impl Renderer for Transition {
    fn duration(&self) -> u64 {
        self.duration
    }

    fn render(&self, before: &Bitmap, after: &Bitmap, area: Rect, elapsed: u64) -> Bitmap {
        let last = self.last_phase((before.width(), before.height()));
        let phase = (elapsed.min(self.duration) * last as u64 / self.duration.max(1)) as i32;
        if phase == 0 {
            return before.crop(area);
        }
        if phase >= last {
            return after.crop(area);
        }
        let mut dest = before.crop(area);
        let area = area.intersect(&before.bounds());
        match &self.effect {
            Effect::CrossFade => self.cross_fade(&mut dest, after, area, phase as u32),
            Effect::Universal { rule, vague } => self.universal(&mut dest, after, area, rule, phase, *vague),
            Effect::Scroll { from, stay } => scroll(&mut dest, before, after, area, (*from, *stay), phase),
        }
        dest
    }
}

fn scroll(
    dest: &mut Bitmap,
    before: &Bitmap,
    after: &Bitmap,
    area: Rect,
    (from, stay): (Side, Stay),
    phase: i32,
) {
    let (width, height) = (before.width(), before.height());
    let direction = match from {
        Side::Left => (1, 0),
        Side::Top => (0, 1),
        Side::Right => (-1, 0),
        Side::Bottom => (0, -1),
    };
    let moved = (direction.0 * phase, direction.1 * phase);
    let entering = (moved.0 - direction.0 * width, moved.1 - direction.1 * height);
    let before_at = if stay == Stay::Before { (0, 0) } else { moved };
    let after_at = if stay == Stay::After { (0, 0) } else { entering };
    let layers = [(before, before_at), (after, after_at)];
    // 動いている側が手前に見える。
    let order = if stay == Stay::After { [1, 0] } else { [0, 1] };
    for index in order {
        let (image, (x, y)) = layers[index];
        dest.copy(x - area.left, y - area.top, image, image.bounds());
    }
}

#[cfg(test)]
mod tests {
    use super::{extended::*, nagano::*, scene::*, *};

    #[test]
    fn starts_and_ends_with_the_given_images() {
        let (before, after) = (Bitmap::new(4, 2, 0xff00_0000), Bitmap::new(4, 2, 0xffff_ffff));
        for effect in [
            Effect::CrossFade,
            Effect::Universal {
                rule: Mask::new(4, 2, 128),
                vague: 64,
            },
            Effect::Scroll {
                from: Side::Left,
                stay: Stay::Neither,
            },
        ] {
            let transition = Transition {
                effect,
                alpha: AlphaKind::Opaque,
                duration: 100,
            };
            let at = |elapsed| transition.render(&before, &after, before.bounds(), elapsed);
            assert_eq!(at(0).pixels(), before.pixels());
            assert_eq!(at(100).pixels(), after.pixels());
        }
    }

    #[test]
    fn scrolls_in_from_the_left() {
        let (before, after) = (
            Bitmap::from_pixels(4, 1, vec![1, 2, 3, 4]),
            Bitmap::from_pixels(4, 1, vec![5, 6, 7, 8]),
        );
        let effect = Effect::Scroll {
            from: Side::Left,
            stay: Stay::Neither,
        };
        let transition = Transition {
            effect,
            alpha: AlphaKind::Opaque,
            duration: 4,
        };
        assert_eq!(
            transition.render(&before, &after, before.bounds(), 1).pixels(),
            [8, 1, 2, 3]
        );
        assert_eq!(
            transition
                .render(&before, &after, Rect::new(1, 0, 2, 1), 3)
                .pixels(),
            [7, 8]
        );
    }

    /// どの効果も、始まりでは元の画像に近く、終わると次の画像になり、途中でも必ず描ける。
    #[test]
    fn draws_every_effect() {
        let picture = |color: u32| {
            Bitmap::from_pixels(
                96,
                70,
                (0..96 * 70).map(|index| color | (index % 96 * 2)).collect(),
            )
        };
        let (before, after) = (picture(0xff80_0000), picture(0xff00_8000));
        let center = (None, None);
        let scenes: Vec<(&str, Box<dyn Scene>)> = vec![
            (
                "wave",
                Box::new(Wave {
                    height: 50,
                    frequency: 0.2,
                    backgrounds: [0; 2],
                    dense: Dense::Middle,
                }),
            ),
            ("mosaic", Box::new(Mosaic { largest: 30 })),
            ("turn", Box::new(Turn { background: 0 })),
            (
                "rotatevanish",
                Box::new(RotateZoom {
                    zoom: [1.0, 0.0],
                    accel: 2.0,
                    twist: 2.0,
                    twist_accel: 2.0,
                    center,
                    moves_before: true,
                }),
            ),
            (
                "rotateswap",
                Box::new(RotateSwap {
                    background: 0,
                    twist: 1.0,
                }),
            ),
            (
                "ripple",
                Box::new(Ripple {
                    center,
                    width: 128,
                    roundness: 1.0,
                    speed: 6.0,
                    drift: 24,
                }),
            ),
            (
                "scatter",
                Box::new(Scatter {
                    rule: picture(0xff40_2000),
                    motions: [(10.0, 100.0), (10.0, 0.0)].map(|(speed, accel)| Motion {
                        speed,
                        accel,
                        bound: 0,
                    }),
                }),
            ),
            (
                "blurfade",
                Box::new(BlurFade {
                    blur: Blur::Average,
                    exponent: 1.0,
                    widths: [(8, 8); 2],
                }),
            ),
            ("scanline", Box::new(ScanLine)),
            ("zoomfade", Box::new(ZoomFade { zooms: [1.0, 2.0] })),
            (
                "rgbfade",
                Box::new(RgbFade {
                    delays: [0, 100, 200, 0],
                }),
            ),
            (
                "spin",
                Box::new(Spin {
                    kinds: [
                        SpinKind::Box { is_reversed: false },
                        SpinKind::Box { is_reversed: true },
                    ],
                }),
            ),
            (
                "flutter",
                Box::new(Flutter {
                    back: 0,
                    alpha: 255,
                    slip: 8,
                }),
            ),
            ("book", Box::new(Book { is_forward: true })),
            ("honeyturn", Box::new(HoneyTurn::new(16, (96, 70)))),
            (
                "morphing",
                Box::new(Morphing {
                    triangles: vec![[
                        [(0.0, 0.0), (50.0, 0.0), (0.0, 50.0)],
                        [(9.0, 9.0), (90.0, 0.0), (0.0, 60.0)],
                    ]],
                }),
            ),
            (
                "multiripple",
                Box::new(MultiRipple::new(
                    &RippleShape {
                        count: 3,
                        wave_count: 2,
                        width: 32,
                        drift: 9,
                        roundness: 1.0,
                        last_delay: 1.5,
                    },
                    (96, 70),
                    100,
                    {
                        let mut places = [70, 50, 10, 20].into_iter().cycle();
                        move || places.next().unwrap()
                    },
                )),
            ),
        ];
        let distance = |left: &Bitmap, right: &Bitmap| {
            let differs = |(left, right): (&u32, &u32)| {
                left.to_le_bytes()
                    .iter()
                    .zip(right.to_le_bytes())
                    .any(|(left, right)| left.abs_diff(right) > 8)
            };
            left.pixels()
                .iter()
                .zip(right.pixels())
                .filter(|pair| differs(*pair))
                .count()
        };
        for (name, scene) in scenes {
            let animated = Animated {
                scene,
                alpha: AlphaKind::Opaque,
                duration: 100,
            };
            let at = |elapsed| animated.render(&before, &after, before.bounds(), elapsed);
            assert_eq!(at(100).pixels(), after.pixels(), "{name}");
            assert!(
                distance(&at(0), &before) < 96 * 70 / 8,
                "{name} の始まり {}",
                distance(&at(0), &before)
            );
            assert!(
                distance(&at(50), &before) > 0 && distance(&at(99), &before) > 0,
                "{name}"
            );
            // 一部だけを描いても、同じ結果になる。
            let part = Rect::new(20, 10, 30, 40);
            assert_eq!(
                animated.render(&before, &after, part, 50).pixels(),
                at(50).crop(part).pixels(),
                "{name}"
            );
        }
    }
}
