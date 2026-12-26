//! レイヤーの親子と前後の関係、位置と大きさ。

use std::rc::{Rc, Weak};

use krkrz_graphics::{Bitmap, Mask, Rect};
use krkrz_tjs2::{Error, Result};

use super::{Layer, LayerType, not_drawable};
use crate::images::LoadedImage;

impl Layer {
    pub(super) fn is_same(&self, other: &Layer) -> bool {
        std::ptr::eq(self, other)
    }

    pub(super) fn is_inside(&self, ancestor: &Layer) -> bool {
        self.is_same(ancestor) || self.parent().is_some_and(|parent| parent.is_inside(ancestor))
    }

    pub(super) fn ancestors(&self) -> impl Iterator<Item = Rc<Layer>> {
        std::iter::successors(self.parent(), |layer| layer.parent())
    }

    pub(super) fn join(&self, parent: &Rc<Layer>) -> Result<()> {
        if parent.is_inside(self) {
            return Err(Error::message("自分自身や、自分の子を親にすることはできません"));
        }
        if let (Some(own), Some(other)) = (self.manager(), parent.manager())
            && !Rc::ptr_eq(&own, &other)
        {
            return Err(Error::message("別のプライマリレイヤーの下には移動できません"));
        }
        self.part();
        self.parent.replace(Rc::downgrade(parent));
        let mut children = parent.children.borrow_mut();
        if parent.absolute_order_mode.get()
            && let Some(last) = children.last()
        {
            self.absolute_order.set(last.absolute_order.get() + 1);
        }
        children.push(self.shared());
        drop(children);
        self.update_all();
        Ok(())
    }

    pub(super) fn part(&self) {
        self.update_all();
        if let Some(manager) = self.manager() {
            manager.forget_tree(self);
        }
        let parent = self.parent.replace(Weak::new()).upgrade();
        if let Some(parent) = parent {
            let removed = {
                let mut children = parent.children.borrow_mut();
                let position = children.iter().position(|child| self.is_same(child));
                position.map(|position| children.remove(position))
            };
            drop(removed);
        }
    }

    pub(super) fn order(&self) -> i32 {
        let position = |parent: Rc<Layer>| {
            parent
                .children
                .borrow()
                .iter()
                .position(|child| self.is_same(child))
        };
        self.parent().and_then(position).unwrap_or(0) as i32
    }

    fn sibling_parent(&self) -> Result<Rc<Layer>> {
        self.parent()
            .ok_or_else(|| Error::message("プライマリレイヤーや兄弟のないレイヤーの順番は変えられません"))
    }

    fn change_order(&self, parent: &Layer, to: usize) {
        {
            let mut children = parent.children.borrow_mut();
            let Some(from) = children.iter().position(|child| self.is_same(child)) else {
                return;
            };
            let to = to.min(children.len() - 1);
            if from == to {
                return;
            }
            let child = children.remove(from);
            children.insert(to, child);
        }
        self.update_all();
    }

    pub(super) fn set_order(&self, order: i32) -> Result<()> {
        let parent = self.sibling_parent()?;
        parent.set_absolute_order_mode(false);
        self.change_order(&parent, order.max(0) as usize);
        Ok(())
    }

    pub(super) fn move_next_to(&self, other: &Layer, is_before: bool) -> Result<()> {
        let parent = self.sibling_parent()?;
        parent.set_absolute_order_mode(false);
        if self.is_same(other) || !other.parent().is_some_and(|other| Rc::ptr_eq(&other, &parent)) {
            return Err(Error::message(
                "自分自身や、兄弟でないレイヤーの前後には移動できません",
            ));
        }
        let (own, other) = (self.order(), other.order());
        let to = if own < other {
            other - i32::from(!is_before)
        } else {
            other + i32::from(is_before)
        };
        self.change_order(&parent, to as usize);
        Ok(())
    }

    pub(super) fn absolute_order(&self) -> i32 {
        match self.parent() {
            None => 0,
            Some(parent) if parent.absolute_order_mode.get() => self.absolute_order.get(),
            Some(_) => self.order(),
        }
    }

    pub(super) fn set_absolute_order(&self, order: i32) -> Result<()> {
        let parent = self.sibling_parent()?;
        parent.set_absolute_order_mode(true);
        let to = {
            let children = parent.children.borrow();
            let others = children.iter().filter(|child| !self.is_same(child));
            others
                .take_while(|child| child.absolute_order.get() < order)
                .count()
        };
        self.change_order(&parent, to);
        self.absolute_order.set(order);
        Ok(())
    }

    pub(super) fn set_absolute_order_mode(&self, is_absolute: bool) {
        if self.absolute_order_mode.replace(is_absolute) != is_absolute && is_absolute {
            for (index, child) in self.children.borrow().iter().enumerate() {
                child.absolute_order.set(index as i32);
            }
        }
    }

    /// 木の中の位置を入れ替える。`keeps_children` なら、子はその場に残す。
    pub(super) fn exchange(&self, other: &Rc<Layer>, keeps_children: bool) -> Result<()> {
        if self.is_same(other) {
            return Ok(());
        }
        let myself = self.shared();
        let place = |layer: &Layer| {
            let parent = layer.parent();
            let is_absolute = parent
                .as_ref()
                .is_none_or(|parent| parent.absolute_order_mode.get());
            (parent, is_absolute, layer.absolute_order())
        };
        let (own_place, other_place) = (place(self), place(other));
        let own_top = std::iter::once(myself.clone()).chain(self.ancestors());
        let own_link = own_top
            .zip(self.ancestors())
            .find(|(_, parent)| Rc::ptr_eq(parent, other))
            .map(|link| link.0);
        let other_top = std::iter::once(other.clone()).chain(other.ancestors());
        let other_link = other_top
            .zip(other.ancestors())
            .find(|(_, parent)| Rc::ptr_eq(parent, &myself))
            .map(|link| link.0);
        let manager = self.manager();
        let (is_primary, is_other_primary) = (self.is_primary(), other.is_primary());
        if let Some(manager) = manager.as_ref().filter(|_| is_primary || is_other_primary) {
            manager.detach_primary();
        }
        self.part();
        other.part();
        // 一方がもう一方の祖先なら、間をつなぐ子も付け替える。
        let link = own_link.as_ref().filter(|link| !link.is_same(self));
        let other_link_between = other_link.as_ref().filter(|link| !link.is_same(other));
        link.into_iter()
            .chain(other_link_between)
            .for_each(|link| link.part());

        let take_children = |layer: &Layer| {
            if !keeps_children {
                return Vec::new();
            }
            let children: Vec<_> = layer
                .children()
                .into_iter()
                .map(|child| (child.absolute_order(), child))
                .collect();
            children.iter().for_each(|(_, child)| child.part());
            children
        };
        let (own_children, other_children) = (take_children(self), take_children(other));
        let swapped = |parent: &Option<Rc<Layer>>, layer: &Rc<Layer>, replacement: &Rc<Layer>| {
            parent.as_ref().map(|parent| {
                if Rc::ptr_eq(parent, layer) {
                    replacement.clone()
                } else {
                    parent.clone()
                }
            })
        };
        let own_parent = swapped(&other_place.0, &myself, other);
        let other_parent = swapped(&own_place.0, other, &myself);
        if let Some(parent) = &own_parent {
            self.join(parent)?;
        }
        if let Some(parent) = &other_parent {
            other.join(parent)?;
        }
        let both_absolute = self.absolute_order_mode.get() && other.absolute_order_mode.get();
        for (parent, children) in [(other, own_children), (&myself, other_children)] {
            for (order, child) in children {
                child.join(parent)?;
                if both_absolute {
                    child.set_absolute_order(order)?;
                }
            }
        }
        if let Some(link) = link {
            link.join(&myself)?;
        }
        if let Some(link) = other_link_between {
            link.join(other)?;
        }
        if let Some(manager) = manager {
            if is_primary {
                manager.attach_primary(other);
            }
            if is_other_primary {
                manager.attach_primary(&myself);
            }
        }
        let restore = |layer: &Layer,
                       parent: &Option<Rc<Layer>>,
                       (_, is_absolute, order): &(_, bool, i32)| {
            match parent {
                Some(parent) if parent.absolute_order_mode.get() != *is_absolute => Ok(()),
                Some(_) if *is_absolute => layer.set_absolute_order(*order),
                Some(_) => layer.set_order(*order),
                None => Ok(()),
            }
        };
        // 奥になる方から戻すと、同じ親でも順番がずれない。
        if other_place.2 < own_place.2 {
            restore(self, &own_parent, &other_place)?;
            restore(other, &other_parent, &own_place)
        } else {
            restore(other, &other_parent, &own_place)?;
            restore(self, &own_parent, &other_place)
        }
    }

    pub(super) fn is_node_visible(&self) -> bool {
        self.visible.get() && self.ancestors().all(|layer| layer.visible.get())
    }

    pub(super) fn set_visible(&self, visible: bool) -> Result<()> {
        if self.visible.get() == visible {
            return Ok(());
        }
        if !visible && self.is_primary() {
            return Err(Error::message("プライマリレイヤーは非表示にできません"));
        }
        self.update_all();
        self.visible.set(visible);
        self.update_all();
        match self.manager().filter(|_| !visible) {
            Some(manager) => manager.blur_tree(self),
            None => Ok(()),
        }
    }

    pub(super) fn set_opacity(&self, opacity: i32) -> Result<()> {
        if self.opacity.get() != opacity {
            if self.is_primary() && opacity != 255 {
                return Err(Error::message("プライマリレイヤーは半透明にできません"));
            }
            self.update_all();
            self.opacity.set(opacity);
            self.update_all();
        }
        Ok(())
    }

    pub(crate) fn set_position(&self, left: i32, top: i32) -> Result<()> {
        if (self.left.get(), self.top.get()) == (left, top) {
            return Ok(());
        }
        if self.is_primary() {
            return Err(Error::message("プライマリレイヤーは移動できません"));
        }
        self.update_placement(|| {
            self.left.set(left);
            self.top.set(top);
        });
        Ok(())
    }

    pub(crate) fn set_size(&self, width: i32, height: i32) -> Result<()> {
        if width < 0 || height < 0 {
            return Err(Error::message("レイヤーの大きさが正しくありません"));
        }
        if self.size() == (width, height) {
            return Ok(());
        }
        self.update_all();
        self.width.set(width);
        self.height.set(height);
        let image_size = self.image.bounds().map(|image| (image.width(), image.height()));
        if let Some((image_width, image_height)) = image_size {
            let needed = (width - self.image_left.get(), height - self.image_top.get());
            if image_width < needed.0 || image_height < needed.1 {
                self.resize_image(image_width.max(needed.0), image_height.max(needed.1));
            }
        }
        self.update_all();
        Ok(())
    }

    fn resize_image(&self, width: i32, height: i32) {
        let neutral_color = self.neutral_color.get();
        if let Some(image) = self.image.borrow_mut().as_mut() {
            image.resize(width, height, neutral_color);
        }
        if let Some(province) = self.province.borrow_mut().as_mut() {
            province.resize(width, height, 0);
        }
        self.reset_clip();
    }

    /// 画像の大きさを変え、画像より大きくならないようレイヤーも縮める。
    pub(super) fn set_image_size(&self, width: i32, height: i32) -> Result<()> {
        if width <= 0 || height <= 0 {
            return Err(Error::message("画像の大きさが正しくありません"));
        }
        if self.image.bounds().is_none() {
            return Err(not_drawable());
        }
        self.resize_image(width, height);
        self.fit_to_image()?;
        self.update_all();
        Ok(())
    }

    pub(super) fn fit_to_image(&self) -> Result<()> {
        let Some((width, height)) = self.image.bounds().map(|image| (image.width(), image.height())) else {
            return Ok(());
        };
        let (own_width, own_height) = self.size();
        let left = self.image_left.get().max(own_width.min(width) - width);
        let top = self.image_top.get().max(own_height.min(height) - height);
        self.image_left.set(left);
        self.image_top.set(top);
        self.set_size(own_width.min(width + left), own_height.min(height + top))
    }

    pub(super) fn set_image_position(&self, left: i32, top: i32) -> Result<()> {
        let image = self.image.bounds().ok_or_else(not_drawable)?;
        let (width, height) = self.size();
        if left > 0 || top > 0 || image.width() + left < width || image.height() + top < height {
            return Err(Error::message("画像の位置が正しくありません"));
        }
        if self.image_left.replace(left) != left || self.image_top.replace(top) != top {
            self.update_all();
        }
        Ok(())
    }

    pub(super) fn reset_clip(&self) {
        self.clip.set(self.image_bounds());
    }

    pub(super) fn set_clip(&self, area: Rect) {
        self.clip.set(area.intersect(&self.image_bounds()));
    }

    pub(super) fn set_kind(&self, kind: LayerType) {
        if self.kind.get() == kind {
            return;
        }
        self.update_all();
        self.kind.set(kind);
        self.neutral_color.set(kind.neutral_color());
        if !kind.can_have_image() {
            self.image.replace(None);
            self.province.replace(None);
        } else if self.image.bounds().is_none() {
            self.allocate_image();
        }
        self.update_all();
    }

    pub(super) fn allocate_image(&self) {
        let (width, height) = self.size();
        self.image.replace(Some(Bitmap::new(
            width.max(1),
            height.max(1),
            self.neutral_color.get(),
        )));
        self.image_left.set(0);
        self.image_top.set(0);
        self.reset_clip();
        self.update_all();
    }

    pub fn edit_province(&self, operation: impl FnOnce(&mut Mask, Rect)) -> Result<()> {
        let size = self
            .image
            .bounds()
            .map(|image| (image.width(), image.height()))
            .ok_or_else(not_drawable)?;
        let mut province = self.province.borrow_mut();
        operation(
            province.get_or_insert_with(|| Mask::new(size.0, size.1, 0)),
            self.clip.get(),
        );
        self.image_modified.set(true);
        Ok(())
    }

    pub(super) fn assign_images(&self, source: &Layer) -> Result<()> {
        match source.image.loading() {
            Some(loading) if self.kind.get().can_have_image() => self.show_loaded(loading, source.province()),
            _ => self.replace_image(source.image(), source.province()),
        }
    }

    pub(super) fn replace_image(&self, image: Option<Bitmap>, province: Option<Mask>) -> Result<()> {
        if image.is_some() && !self.kind.get().can_have_image() {
            return Err(not_drawable());
        }
        self.image.replace(image);
        self.image_replaced(province)
    }

    /// 読み込んだ画像に置き換える。展開は待たない。
    pub(super) fn show_loaded(&self, image: Rc<LoadedImage>, province: Option<Mask>) -> Result<()> {
        self.image.load(image);
        self.image_replaced(province)
    }

    fn image_replaced(&self, province: Option<Mask>) -> Result<()> {
        self.province.replace(province);
        self.image_modified.set(true);
        self.fit_to_image()?;
        self.reset_clip();
        self.update_all();
        Ok(())
    }

    /// 木の最上位の座標から、自身の座標へのずれ。
    pub(super) fn offset_from_primary(&self) -> (i32, i32) {
        let own = (self.left.get(), self.top.get());
        self.ancestors()
            .fold(own, |(x, y), layer| (x + layer.left.get(), y + layer.top.get()))
    }

    /// 奥から手前の順に並べた、自身とすべての子孫。
    pub(super) fn collect(&self, nodes: &mut Vec<Rc<Layer>>) {
        nodes.push(self.shared());
        for child in self.children() {
            child.collect(nodes);
        }
    }
}

impl Layer {
    /// 表示中のレイヤーを、奥から順に 1 行ずつ書き出す。調査用。
    pub fn describe(&self, depth: usize, output: &mut String) {
        if !self.visible.get() {
            return;
        }
        let image = self.image.bounds().map_or(String::new(), |image| {
            format!(" 画像 {}x{}", image.width(), image.height())
        });
        output.push_str(&format!(
            "{}{} [{}, {}, {}x{}] 不透明度 {} 種類 {}{image}\n",
            "  ".repeat(depth),
            self.name.borrow(),
            self.left.get(),
            self.top.get(),
            self.width.get(),
            self.height.get(),
            self.opacity.get(),
            self.kind.get().0,
        ));
        for child in self.children.borrow().iter() {
            child.describe(depth + 1, output);
        }
    }
}
