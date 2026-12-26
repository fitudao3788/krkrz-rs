//! レイヤーを重ねて 1 枚の画像にする。

use krkrz_graphics::{Bitmap, Blend, Rect, color_map::Surface, pile::Pile};
use krkrz_tjs2::Result;

use super::{Layer, LayerType};

impl Layer {
    /// 自身の `area` の部分を描き直させる。
    pub(super) fn update(&self, area: Rect) {
        self.forget_composite();
        let mut area = area.intersect(&self.bounds());
        let mut layer = self.shared();
        loop {
            if !layer.visible.get() || area.is_empty() {
                return;
            }
            let Some(parent) = layer.parent() else { break };
            area = if layer.is_stretched() {
                parent.bounds()
            } else {
                area.offset(layer.left.get(), layer.top.get())
                    .intersect(&parent.bounds())
            };
            layer = parent;
        }
        if let Some(manager) = layer.manager().filter(|_| layer.is_primary()) {
            manager.add_dirty(area);
        }
    }

    pub(super) fn update_all(&self) {
        self.update(self.bounds());
    }

    /// 位置だけが変わるとき。自身の重ね合わせ済みの画像は使い続けられる。
    pub(super) fn update_placement(&self, change: impl FnOnce()) {
        let update_parent = || {
            if let Some(parent) = self.parent().filter(|_| self.visible.get()) {
                parent.update(self.area());
            }
        };
        update_parent();
        change();
        update_parent();
    }

    fn forget_composite(&self) {
        self.composite.replace(None);
        for layer in self.ancestors() {
            layer.composite.replace(None);
        }
        // 切り替え後の画像として使われているときは、使う側も変わる。
        let target = self.transition_target.borrow().upgrade();
        if let Some(target) = target {
            target.composite.replace(None);
        }
    }

    fn visible_children(&self) -> Vec<std::rc::Rc<Layer>> {
        let children = self.children.borrow();
        children
            .iter()
            .filter(|child| child.visible.get() && child.opacity.get() != 0)
            .cloned()
            .collect()
    }

    /// 自身の画像だけを切り出す。
    pub(super) fn own_image(&self, area: Rect) -> Bitmap {
        match &*self.image.borrow() {
            Some(image) => image.crop(area.offset(-self.image_left.get(), -self.image_top.get())),
            None => Bitmap::new(area.width(), area.height(), self.empty_color()),
        }
    }

    pub(super) fn draw_children(&self, target: &mut Pile, (x, y): (i32, i32), clip: Rect, surface: Surface) {
        for child in self.visible_children() {
            child.draw_onto(target, (x + child.left.get(), y + child.top.get()), clip, surface);
        }
    }

    /// 自身と子だけを、最上位の座標で `target` に重ねる。
    pub fn draw_alone(&self, target: &mut Bitmap) {
        let clip = target.bounds();
        self.draw_onto(
            &mut Pile::new(target),
            self.offset_from_primary(),
            clip,
            Surface::Opaque { hold_alpha: false },
        );
    }

    /// 子まで重ねた、自身の `area` の部分。
    pub(super) fn complete(&self, area: Rect) -> Bitmap {
        if let Some(composite) = &*self.composite.borrow() {
            return composite.crop(area);
        }
        let mut image = match &*self.transition.borrow() {
            Some(running) if running.with_children => return running.render(self, area),
            // 子は切り替わらずに、手前に見え続ける。
            Some(running) => running.render(self, area),
            None => self.own_image(area),
        };
        let clip = image.bounds();
        self.draw_children(
            &mut Pile::new(&mut image),
            (-area.left, -area.top),
            clip,
            self.kind.get().surface(),
        );
        image
    }

    /// 最上位のレイヤーとして、`screen` の `area` の部分を描き直す。
    pub(super) fn draw_to_screen(&self, screen: &mut Bitmap, area: Rect) {
        if self.composite.borrow().is_some() || self.transition.borrow().is_some() {
            let image = self.complete(area);
            return screen.copy(area.left, area.top, &image, image.bounds());
        }
        let mut pile = Pile::new(screen);
        match &*self.image.borrow() {
            Some(image) => {
                let source = area.offset(-self.image_left.get(), -self.image_top.get());
                pile.draw(area.left, area.top, image, source, Blend::COPY);
            }
            None => pile.fill(area, self.empty_color()),
        }
        self.draw_children(&mut pile, (0, 0), area, self.kind.get().surface());
    }

    /// 画像がないときの色。
    fn empty_color(&self) -> u32 {
        if self.kind.get() == LayerType::OPAQUE {
            self.neutral_color.get()
        } else {
            0
        }
    }

    /// 切り替え効果を除いた、子まで重ねた全体の画像。
    pub(super) fn composite_without_transition(&self) -> Bitmap {
        if let Some(composite) = &*self.composite.borrow() {
            return composite.clone();
        }
        let mut image = self.own_image(self.bounds());
        self.draw_children(
            &mut Pile::new(&mut image),
            (0, 0),
            self.bounds(),
            self.kind.get().surface(),
        );
        image
    }

    /// `target` の座標 (x, y) に自身を重ねる。
    fn draw_onto(&self, target: &mut Pile, (x, y): (i32, i32), clip: Rect, surface: Surface) {
        if self.is_stretched() {
            return self.draw_stretched_onto(target.target(), (x, y), clip, surface);
        }
        let place = self.bounds().offset(x, y).intersect(&clip);
        if place.is_empty() {
            return;
        }
        let (kind, opacity) = (self.kind.get(), self.opacity.get());
        let blend = Blend::new(
            kind.method(surface),
            opacity,
            surface != Surface::Opaque { hold_alpha: false },
        );
        let area = place.offset(-x, -y);
        let has_children = self
            .children
            .borrow()
            .iter()
            .any(|child| child.visible.get() && child.opacity.get() != 0);
        if self.transition.borrow().is_none() && self.composite.borrow().is_none() {
            let is_opaque = kind == LayerType::OPAQUE
                && opacity == 255
                && surface == Surface::Opaque { hold_alpha: false };
            let is_direct = !has_children || is_opaque;
            let source = area.offset(-self.image_left.get(), -self.image_top.get());
            if is_direct && let Some(picture) = self.image.transformed() {
                target.draw_transformed(place.left, place.top, picture, source, blend);
                return self.draw_children(target, (x, y), place, surface);
            }
            let image = self.image.borrow();
            if let Some(image) = image.as_ref().filter(|_| is_direct) {
                target.draw(place.left, place.top, image, source, blend);
                return self.draw_children(target, (x, y), place, surface);
            }
            if image.is_none() && !has_children {
                return;
            }
            if kind == LayerType::BINDER && opacity == 255 {
                return self.draw_children(target, (x, y), place, surface);
            }
        }
        let image = if self.is_cached.get() && self.transition.borrow().is_none() {
            let whole = self.composite_without_transition();
            self.composite.replace(Some(whole.clone()));
            whole.crop(area)
        } else {
            self.complete(area)
        };
        target.draw(place.left, place.top, &image, image.bounds(), blend);
    }

    /// 重ねる前に `onPaint` を呼ぶ。
    pub(super) fn call_paint(&self) -> Result<()> {
        if self.visible.get() {
            if self.calls_paint.replace(false) {
                self.fire("onPaint", &[])?;
            }
            for child in self.children() {
                child.call_paint()?;
            }
        }
        Ok(())
    }
}
