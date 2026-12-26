//! 描画装置が画面に出すときに行う、レイヤーごとの拡大縮小。
//!
//! 効くのは、画面の部品をまとめる `ltBinder` のレイヤーだけ。
//! 原作の D3D の装置は、背景や立ち絵を土台のレイヤーと別に描き、カメラの倍率で縮める。
//! ここではどちらも土台の子なので、土台まで縮めると二重になる。

use krkrz_graphics::{Bitmap, Blend, Rect, color_map::Surface, pile::Pile};

use super::{Layer, LayerType};

const LINEAR: i64 = 2;

/// 中央を基準に拡大してから、`offset` だけずらす。
#[derive(Clone, Copy, PartialEq)]
pub struct Stretch {
    pub scale: (f64, f64),
    pub offset: (f64, f64),
}

impl Default for Stretch {
    fn default() -> Self {
        Self {
            scale: (1.0, 1.0),
            offset: (0.0, 0.0),
        }
    }
}

impl Stretch {
    fn apply(value: f64, length: i32, scale: f64, offset: f64) -> f64 {
        let center = f64::from(length) / 2.0;
        (value - center) * scale + center + offset
    }

    fn area(&self, (width, height): (i32, i32)) -> Rect {
        let x = |value: i32| Self::apply(value.into(), width, self.scale.0, self.offset.0).round() as i32;
        let y = |value: i32| Self::apply(value.into(), height, self.scale.1, self.offset.1).round() as i32;
        Rect {
            left: x(0),
            top: y(0),
            right: x(width),
            bottom: y(height),
        }
    }

    fn undo(&self, (x, y): (i32, i32), (width, height): (i32, i32)) -> (i32, i32) {
        let undo = |value: i32, length: i32, scale: f64, offset: f64| {
            let center = f64::from(length) / 2.0;
            ((f64::from(value) - offset - center) / scale + center).round() as i32
        };
        (
            undo(x, width, self.scale.0, self.offset.0),
            undo(y, height, self.scale.1, self.offset.1),
        )
    }
}

impl Layer {
    pub(super) fn is_stretched(&self) -> bool {
        self.kind.get() == LayerType::BINDER && self.stretch.get() != Stretch::default()
    }

    pub fn screen_stretch(&self) -> Stretch {
        self.stretch.get()
    }

    pub fn set_screen_stretch(&self, stretch: Stretch) {
        if self.stretch.replace(stretch) != stretch
            && let Some(parent) = self.parent().filter(|_| self.visible.get())
        {
            parent.update_all();
        }
    }

    /// 親の座標を、自身の座標に直す。
    pub(super) fn parent_to_local(&self, (x, y): (i32, i32)) -> (i32, i32) {
        let position = (x - self.left.get(), y - self.top.get());
        if self.is_stretched() {
            self.stretch.get().undo(position, self.size())
        } else {
            position
        }
    }

    pub(super) fn draw_stretched_onto(
        &self,
        target: &mut Bitmap,
        (x, y): (i32, i32),
        clip: Rect,
        surface: Surface,
    ) {
        let mut image = Bitmap::new(self.width.get(), self.height.get(), 0);
        self.draw_children(&mut Pile::new(&mut image), (0, 0), self.bounds(), Surface::Alpha);
        let blend = Blend::new(
            LayerType::ALPHA.method(surface),
            self.opacity.get(),
            surface != Surface::Opaque { hold_alpha: false },
        );
        let area = self.stretch.get().area(self.size()).offset(x, y);
        target.draw_stretched(clip, area, &image, image.bounds(), blend, LINEAR, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretches_around_the_center() {
        let size = (1280, 720);
        let zoomed = Stretch {
            scale: (1.5, 1.5),
            offset: (0.0, 0.0),
        };
        assert_eq!(zoomed.area(size), Rect::new(-320, -180, 1920, 1080));
        assert_eq!(zoomed.undo((-320, 900), size), (0, 720));
        let moved = Stretch {
            scale: (0.85, 0.85),
            offset: (-96.0, -54.0),
        };
        assert_eq!(moved.area(size), Rect::new(0, 0, 1088, 612));
    }
}
