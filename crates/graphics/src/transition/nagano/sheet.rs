//! 紙や板のように、画像を動かして切り替える効果。

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, SQRT_2};

use super::{Images, Moment, Scene, Shader, clamped, pixel};
use crate::blend::mix_all;

const WHITE: u32 = 0xffff_ffff;
const BLACK: u32 = 0xff00_0000;
/// 原作が使う円周率。
const ROUGH_PI: f64 = 3.141_592_635_897_932_3;

/// 色を暗くする。不透明度は変えない。
fn darkened(color: u32, strength: i32) -> u32 {
    toned(color, |part| part + (-(part * strength.max(0)) >> 8))
}

/// 色を明るくする。不透明度は変えない。
fn lightened(color: u32, strength: i32) -> u32 {
    toned(color, |part| part + (((255 - part) * strength.max(0)) >> 8))
}

fn toned(color: u32, tone: impl Fn(i32) -> i32) -> u32 {
    let [blue, green, red, alpha] = color.to_le_bytes();
    let [blue, green, red] = [blue, green, red].map(|part| tone(i32::from(part)) as u8);
    u32::from_le_bytes([blue, green, red, alpha])
}

/// 箱の面か扉のように、2 つの画像を縦の軸で回す。
pub struct Spin {
    /// 切り替え前と後の画像の動き。
    pub kinds: [SpinKind; 2],
}

#[derive(Clone, Copy)]
pub enum SpinKind {
    /// 動かない。
    Still,
    /// 隣り合う箱の面として回る。
    Box { is_reversed: bool },
    /// 左右の端を軸に回る。
    LeftDoor { is_reversed: bool },
    /// 開きながら奥へ回る。
    RightDoor { is_reversed: bool },
}

/// 画面の 1 列に見える、画像の列と、縦の縮み方 (256 で等倍)。
type Column = Option<(i32, i32)>;

/// 立てた画像の左端と、列が 1 つ進むごとの変化。奥行きは視点からの距離。
struct Panel {
    across: f64,
    across_step: f64,
    depth: f64,
    depth_step: f64,
}

impl SpinKind {
    /// 正面を向いているときの角度は、切り替え前の画像では `turned` が 0、後の画像では直角のとき。
    fn angle(self, turned: f64, is_before: bool) -> f64 {
        match (self, is_before) {
            (Self::Still, _) => 0.0,
            (Self::Box { is_reversed: false }, true) => -FRAC_PI_2 - turned,
            (Self::Box { is_reversed: true }, true) => turned - FRAC_PI_2,
            (Self::Box { is_reversed: false }, false) => turned + ROUGH_PI,
            (Self::Box { is_reversed: true }, false) => -turned,
            (Self::LeftDoor { is_reversed: false }, true) => turned,
            (Self::LeftDoor { is_reversed: true }, true) => -turned,
            (Self::LeftDoor { is_reversed: false }, false) => FRAC_PI_2 - turned,
            (Self::LeftDoor { is_reversed: true }, false) => turned - FRAC_PI_2,
            (Self::RightDoor { is_reversed: false }, true) => ROUGH_PI - turned,
            (Self::RightDoor { is_reversed: true }, true) => turned + ROUGH_PI,
            (Self::RightDoor { is_reversed: false }, false) => turned + FRAC_PI_2,
            (Self::RightDoor { is_reversed: true }, false) => -FRAC_PI_2 - turned,
        }
    }

    fn panel(self, width: i32, angle: f64) -> Panel {
        let half = f64::from(width / 2);
        let length = f64::from(width);
        let distance = length * 2.0;
        match self {
            Self::Still => Panel {
                across: -half,
                across_step: 1.0,
                depth: distance,
                depth_step: 0.0,
            },
            Self::Box { .. } => {
                let (start_sine, start_cosine) = (angle - FRAC_PI_4).sin_cos();
                let (end_sine, end_cosine) = (angle + FRAC_PI_4).sin_cos();
                Panel {
                    across: start_cosine * length / SQRT_2,
                    across_step: (end_cosine - start_cosine) / SQRT_2,
                    depth: start_sine * length / SQRT_2 + half + distance,
                    depth_step: (end_sine - start_sine) / SQRT_2,
                }
            }
            Self::LeftDoor { .. } => Panel {
                across: -half,
                across_step: angle.cos(),
                depth: distance,
                depth_step: angle.sin(),
            },
            Self::RightDoor { .. } => Panel {
                across: (angle.cos() + 0.5) * length,
                across_step: -angle.cos(),
                depth: angle.sin() * length + distance,
                depth_step: -angle.sin(),
            },
        }
    }

    fn columns(self, width: i32, turned: f64, is_before: bool) -> Vec<Column> {
        let panel = self.panel(width, self.angle(turned, is_before));
        let distance = f64::from(width * 2);
        (0..width)
            .map(|x| {
                let seen = f64::from(x - width / 2) / distance;
                let column = if panel.depth_step == 0.0 {
                    (seen * panel.depth - panel.across) / panel.across_step
                } else {
                    // 端の画素が原作と同じ側に決まるよう、割る順もそろえる。
                    let (start, step) = (panel.across / panel.depth, panel.across_step / panel.depth_step);
                    -((start - seen) * (panel.depth / panel.depth_step) / (step - seen))
                };
                let depth = column * panel.depth_step + panel.depth;
                let is_visible = column > -1.0 && column < f64::from(width);
                is_visible.then_some((column as i32, (depth / distance * 256.0) as i32))
            })
            .collect()
    }
}

impl Scene for Spin {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let (width, height) = images.size();
        let turned = moment.elapsed.max(1) as f64 * FRAC_PI_2 / moment.duration as f64;
        let before = self.kinds[0].columns(width, turned, true);
        let after = self.kinds[1].columns(width, turned, false);
        Box::new(move |x, y| {
            let (image, column) = match (before[x as usize], after[x as usize]) {
                // 近い方を手前に描く。
                (Some(before), Some(after)) if after.1 < before.1 => (images.after, after),
                (Some(before), _) => (images.before, before),
                (None, Some(after)) => (images.after, after),
                (None, None) => return 0,
            };
            let middle = height / 2;
            let row = ((column.1 * (y - middle)) >> 8) + middle;
            pixel(image, column.0, row).unwrap_or(0)
        })
    }
}

/// 紙を右下からめくり上げる。
pub struct Flutter {
    /// 紙の裏の色。上位 8 ビットは、表の画像を隠す強さ。
    pub back: u32,
    /// 紙の裏の不透明度。
    pub alpha: u32,
    /// 紙全体が右下へずれる量。
    pub slip: i32,
}

impl Flutter {
    /// めくれた紙の端の、光と影。`rest` は端までの画素数。
    fn shaded(color: u32, rest: i32) -> u32 {
        match rest {
            1..=8 => mix_all(color, BLACK, (255 - rest * 255 / 8) as u32),
            9..=16 => mix_all(color, WHITE, ((rest - 8) * 127 / 8) as u32),
            17..=24 => mix_all(color, WHITE, (127 - (rest - 16) * 127 / 8) as u32),
            _ => color,
        }
    }
}

impl Scene for Flutter {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let (width, height) = images.size();
        let phase = moment.powered(width + height, 2);
        let slip = moment.powered(self.slip.clamp(0, width.min(height)), 3);
        // 折り目の下端。ここから下に、めくれた紙の裏が見える。
        let fold = height - phase - slip;
        let back_top = fold + 8;
        let back_left = width - phase + 8;
        let back_color = self.back | BLACK;
        Box::new(move |x, y| {
            if phase == 0 {
                return clamped(images.before, x, y);
            }
            let paper_right = width.min(width + height - y - phase);
            let color = if y < slip || x < slip || x >= paper_right {
                clamped(images.after, x, y)
            } else {
                clamped(images.before, x - slip, y - slip)
            };
            let shadow_top = fold.max(0);
            if y > shadow_top && y <= back_top {
                let is_shadow = x >= (back_left + 4).max(0) && x < paper_right;
                let strength = (y - shadow_top) * 63 / 8;
                return if is_shadow {
                    mix_all(color, BLACK, strength as u32 & 0xff)
                } else {
                    color
                };
            }
            if y <= back_top || y > back_top + width {
                return color;
            }
            let start = back_left.max(0);
            let end = paper_right.min(back_left + height - slip - 1);
            if !(start..end).contains(&x) {
                return color;
            }
            // 裏には、表の画像が縦横を入れ替えて透けて見える。
            let front = clamped(images.before, y - back_top, height - 1 - (x - back_left));
            let back = mix_all(front, back_color, self.back >> 24);
            Self::shaded(mix_all(color, back, self.alpha), end - x)
        })
    }
}

/// 本のページをめくる。
pub struct Book {
    /// 右のページを左へめくる。
    pub is_forward: bool,
}

impl Scene for Book {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let width = images.size().0;
        let half = width / 2;
        let phase = moment.powered(half, 2);
        let shadow = phase.min(16);
        let depth = f64::from((((half - phase) << 16) / width.max(1) / 2).max(0)).sqrt() as i32;
        Box::new(move |x, y| {
            if phase == 0 {
                return clamped(images.before, x, y);
            }
            if phase >= half {
                return clamped(images.after, x, y);
            }
            // 開いた側の端からの距離。
            let place = if self.is_forward { width - x } else { x };
            let page = phase * 2;
            let is_new = if self.is_forward {
                place <= phase
            } else {
                place < phase
            };
            let is_page = if self.is_forward {
                place <= page
            } else {
                place < page
            };
            if is_new {
                let distance = if self.is_forward { place } else { phase - place };
                return darkened(clamped(images.after, x, y), distance * depth / phase);
            }
            let under = clamped(images.before, x, y);
            if !is_page {
                let rest = page + shadow - place;
                return if rest > 0 {
                    darkened(under, rest * depth / shadow / 2)
                } else {
                    under
                };
            }
            // めくれたページには、切り替え後の画像の反対側が見える。
            let source = if self.is_forward {
                x + page - width
            } else {
                x + width - page
            };
            let color = clamped(images.after, source, y);
            let middle = if self.is_forward {
                (width * 2 - phase * 3) / 2
            } else {
                phase * 3 / 2
            };
            let lit = |strength: i32| lightened(color, strength * depth / phase);
            let unlit = |strength: i32| darkened(color, strength * depth / phase);
            let color = match (self.is_forward, x < middle) {
                (true, true) => lit((middle - x) * 2),
                (true, false) => unlit((x - (width - phase)) * 2 + phase),
                (false, true) => unlit((middle - x) * 2),
                (false, false) => lit(phase / 2 + (x - page) * 2),
            };
            let mixed = mix_all(darkened(under, depth / 2), color, color >> 24);
            mixed & 0x00ff_ffff | under & 0xff00_0000
        })
    }
}
