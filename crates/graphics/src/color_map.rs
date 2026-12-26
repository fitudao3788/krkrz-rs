//! 文字の形など、濃淡だけの画像に色を付けて重ねる。

use crate::{
    Bitmap, Mask, Rect,
    blend::{add_alpha_on_add_alpha, mix, over, premultiply},
    tables::OPACITY,
};

const MAIN: u32 = 0x00ff_ffff;
const ALPHA: u32 = 0xff00_0000;

/// 重ねる先の画像が持つ不透明度の扱い。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// 不透明度を使わない。`hold_alpha` なら元の値を残す。
    Opaque {
        hold_alpha: bool,
    },
    Alpha,
    AddAlpha,
}

impl Bitmap {
    /// `shape` の濃さ (0〜255) に応じて `color` を重ねる。負の `opacity` は不透明度を削る。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_shape(
        &mut self,
        x: i32,
        y: i32,
        shape: &Mask,
        clip: Rect,
        color: u32,
        opacity: i32,
        surface: Surface,
    ) {
        let area = Rect::new(x, y, shape.width(), shape.height()).intersect(&clip);
        if area.is_empty() || opacity == 0 {
            return;
        }
        let source_area = area.offset(-x, -y);
        // 255 を掛けて 256 で割ると、濃い部分が欠けてしまう。
        let strength = opacity.unsigned_abs() + (opacity.unsigned_abs() >> 7);
        let level = |level: u8| (u32::from(level) * strength) >> 8;
        let color = color & MAIN;
        macro_rules! draw {
            ($f:expr) => {{
                let f = $f;
                self.combine(area.left, area.top, shape, source_area, |dest, shape| {
                    for (dest, shape) in dest.iter_mut().zip(shape) {
                        if *shape != 0 {
                            *dest = f(*dest, level(*shape));
                        }
                    }
                })
            }};
        }
        match surface {
            Surface::Alpha if opacity < 0 => {
                draw!(|dest: u32, level: u32| dest & MAIN | ((dest >> 24) * (255 - level)) << 16 & ALPHA);
            }
            Surface::Alpha => {
                let (ratio, result) = (&*OPACITY.ratio, &*OPACITY.result);
                draw!(|dest, level| over(dest, color, level, ratio, result));
            }
            Surface::AddAlpha => {
                draw!(|dest, level| add_alpha_on_add_alpha(dest, premultiply(color | level << 24)))
            }
            Surface::Opaque { hold_alpha: true } => {
                draw!(|dest: u32, level: u32| mix(dest, color, level + (level >> 7)) | dest & ALPHA);
            }
            Surface::Opaque { hold_alpha: false } => {
                draw!(|dest: u32, level: u32| mix(dest, color, level + (level >> 7)));
            }
        }
    }
}
