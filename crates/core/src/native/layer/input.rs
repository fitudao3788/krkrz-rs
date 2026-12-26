//! 入力とフォーカスを、担当するレイヤーに振り分ける。

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use krkrz_graphics::{Bitmap, Rect};
use krkrz_tjs2::{Error, Object, Result, Value};

use super::Layer;
use crate::events::report;

const MOUSE_BUTTONS: i64 = 0x08 | 0x10 | 0x20;
const MODIFIERS: i64 = 0x01 | 0x02 | 0x04;
const SHIFT: i64 = 0x01;

mod key {
    pub const TAB: i64 = 0x09;
    pub const RETURN: i64 = 0x0d;
    pub const ESCAPE: i64 = 0x1b;
    pub const LEFT: i64 = 0x25;
    pub const UP: i64 = 0x26;
    pub const RIGHT: i64 = 0x27;
    pub const DOWN: i64 = 0x28;
}

/// レイヤーの木を表示するもの。
pub trait TreeOwner {
    /// スクリプトから見えるオブジェクト。
    fn owner(&self) -> Option<Object>;
    fn set_cursor(&self, cursor: i64);
    fn set_cursor_position(&self, x: i32, y: i32);
    /// マウスの実際の位置。ウィンドウの外でもよい。分からなければ `None`。
    fn cursor_position(&self) -> Option<(i32, i32)> {
        None
    }
    /// マウスが乗っているレイヤーの説明が変わった。
    fn set_hint(&self, text: &str);
}

/// 1 つのレイヤーの木全体の状態。
#[derive(Default)]
pub struct Manager {
    tree_owner: Option<Weak<dyn TreeOwner>>,
    primary: RefCell<Weak<Layer>>,
    dirty: Cell<Rect>,
    /// 前に見せた画面。使い終わっていれば、次の画面を描く場所にする。
    previous_screen: RefCell<Option<Bitmap>>,
    focused: RefCell<Option<Rc<Layer>>>,
    captured: RefCell<Option<Rc<Layer>>>,
    capture_released: Cell<bool>,
    hovered: RefCell<Option<Rc<Layer>>>,
    mouse: Cell<(i32, i32)>,
    /// 指が触れたレイヤー。離すまで、外に出ても操作を受け取る。
    touched: RefCell<Vec<(i64, Rc<Layer>)>>,
    /// 触れたことを知らせている間の指の番号。知らせた先で解放されたら消える。
    touching: Cell<Option<i64>>,
    modal: RefCell<Vec<Rc<Layer>>>,
    is_changing_focus: Cell<bool>,
    enabled_checks: Cell<u32>,
}

type Found = Option<Option<Rc<Layer>>>;

impl Manager {
    pub fn new(tree_owner: Weak<dyn TreeOwner>) -> Rc<Self> {
        Rc::new(Self {
            tree_owner: Some(tree_owner),
            ..Default::default()
        })
    }

    pub fn tree_owner(&self) -> Option<Rc<dyn TreeOwner>> {
        self.tree_owner.as_ref()?.upgrade()
    }

    pub fn primary(&self) -> Option<Rc<Layer>> {
        self.primary.borrow().upgrade()
    }

    pub fn focused(&self) -> Option<Rc<Layer>> {
        self.focused.borrow().clone()
    }

    pub(super) fn attach_primary(&self, layer: &Rc<Layer>) {
        self.primary.replace(Rc::downgrade(layer));
        layer.visible.set(true);
        layer.opacity.set(255);
        layer.update_all();
    }

    pub(super) fn detach_primary(&self) {
        if let Some(primary) = self.primary() {
            self.forget_tree(&primary);
        }
        self.primary.replace(Weak::new());
    }

    pub(super) fn add_dirty(&self, area: Rect) {
        let dirty = self.dirty.get();
        self.dirty.set(if dirty.is_empty() {
            area
        } else {
            dirty.union(&area)
        });
    }

    /// 変わった部分を `screen` に描く。描いたら真を返す。
    pub fn draw(&self, screen: &mut Bitmap) -> bool {
        let Some(primary) = self.primary() else {
            return false;
        };
        report(primary.call_paint().map(|()| Value::Void), "onPaint");
        let (width, height) = primary.size();
        if (screen.width(), screen.height()) != (width, height) {
            *screen = Bitmap::new(width, height, 0xff00_0000);
            self.dirty.set(primary.bounds());
        }
        let dirty = self.dirty.replace(Rect::default()).intersect(&primary.bounds());
        if dirty.is_empty() {
            return false;
        }
        if dirty == screen.bounds() && screen.is_shared() {
            self.replace_screen(screen);
        }
        primary.draw_to_screen(screen, dirty);
        true
    }

    /// すべてを描き直すので、見せている画面は複製せず、別の画面に取り替える。
    fn replace_screen(&self, screen: &mut Bitmap) {
        let mut previous = self.previous_screen.borrow_mut();
        let next = previous
            .take()
            .filter(|previous| !previous.is_shared() && previous.bounds() == screen.bounds())
            .unwrap_or_else(|| Bitmap::new(screen.width(), screen.height(), 0));
        *previous = Some(std::mem::replace(screen, next));
    }

    /// 木から外れたレイヤーに、入力を送らないようにする。
    pub(super) fn forget_tree(&self, root: &Layer) {
        report(self.blur_tree(root).map(|()| Value::Void), "onBlur");
        let is_captured = self
            .captured
            .borrow()
            .as_ref()
            .is_some_and(|layer| layer.is_inside(root));
        if is_captured {
            self.release_capture();
        }
        self.touched
            .borrow_mut()
            .retain(|(_, layer)| !layer.is_inside(root));
    }

    pub(super) fn blur_tree(&self, root: &Layer) -> Result<()> {
        self.remove_modal(|layer| layer.is_inside(root))?;
        let hovered = self
            .hovered
            .borrow()
            .clone()
            .filter(|layer| layer.is_inside(root));
        if let Some(layer) = hovered {
            self.hovered.replace(None);
            layer.fire("onMouseLeave", &[])?;
        }
        let Some(focused) = self.focused().filter(|layer| layer.is_inside(root)) else {
            return Ok(());
        };
        let next = root.next_focusable()?.filter(|next| !Rc::ptr_eq(next, &focused));
        self.set_focus(next, true)?;
        Ok(())
    }

    /// 奥から手前の順に並べた、すべてのレイヤー。
    pub fn nodes(&self) -> Vec<Rc<Layer>> {
        let mut nodes = Vec::new();
        self.primary().inspect(|primary| primary.collect(&mut nodes));
        nodes
    }

    pub(super) fn set_focus(&self, layer: Option<Rc<Layer>>, direction: bool) -> Result<bool> {
        if layer.as_ref().is_some_and(|layer| !layer.is_node_focusable()) {
            return Ok(false);
        }
        let previous = self.focused();
        let layer = match layer {
            Some(layer) => {
                layer.focus_result.replace(Some(layer.clone()));
                let from = previous
                    .as_ref()
                    .map_or(Value::from(None), |layer| layer.owner_value());
                layer.fire("onBeforeFocus", &[layer.owner_value(), from, direction.into()])?;
                layer.focus_result.take()
            }
            None => None,
        };
        if layer.as_ref().is_some_and(|layer| !layer.is_node_focusable()) {
            return Ok(false);
        }
        let is_same = match (&layer, &previous) {
            (Some(layer), Some(previous)) => Rc::ptr_eq(layer, previous),
            (None, None) => true,
            _ => false,
        };
        if is_same {
            return Ok(false);
        }
        if self.is_changing_focus.replace(true) {
            return Err(Error::message("フォーカスの処理中に、フォーカスは変えられません"));
        }
        self.focused.replace(layer.clone());
        let value = |layer: &Option<Rc<Layer>>| {
            layer
                .as_ref()
                .map_or(Value::from(None), |layer| layer.owner_value())
        };
        let result = previous
            .as_ref()
            .map_or(Ok(()), |previous| previous.fire("onBlur", &[value(&layer)]));
        let result = result.and_then(|()| {
            layer.as_ref().map_or(Ok(()), |layer| {
                layer.fire("onFocus", &[value(&previous), direction.into()])
            })
        });
        self.is_changing_focus.set(false);
        result.map(|()| true)
    }

    pub fn focus(&self, layer: Option<Rc<Layer>>) -> Result<bool> {
        self.set_focus(layer, true)
    }

    pub(super) fn focus_neighbor(&self, is_next: bool) -> Result<Option<Rc<Layer>>> {
        let layer = match self.focused() {
            Some(focused) if is_next => focused.next_focusable()?,
            Some(focused) => focused.previous_focusable()?,
            None => self
                .nodes()
                .into_iter()
                .find(|layer| layer.is_node_focusable() && layer.joins_focus_chain.get()),
        };
        if layer.is_some() {
            self.set_focus(layer.clone(), is_next)?;
        }
        Ok(layer)
    }

    fn current_modal(&self) -> Option<Rc<Layer>> {
        self.modal.borrow().last().cloned()
    }

    pub(super) fn is_blocked(&self, layer: &Layer) -> bool {
        self.current_modal().is_some_and(|modal| !layer.is_inside(&modal))
    }

    pub(super) fn add_modal(&self, layer: &Rc<Layer>) -> Result<()> {
        layer.set_visible(true)?;
        let is_inside_modal = self.current_modal().is_some_and(|modal| layer.is_inside(&modal));
        if is_inside_modal || !layer.is_node_visible() || !layer.enabled.get() {
            return Err(Error::message(
                "無効なレイヤーやモーダルなレイヤーは、モーダルにできません",
            ));
        }
        self.while_changing_enabled(|| {
            let mut nodes = Vec::new();
            layer.collect(&mut nodes);
            let first = nodes
                .into_iter()
                .find(|layer| layer.is_node_focusable() && layer.joins_focus_chain.get());
            self.set_focus(first, true)?;
            self.modal.borrow_mut().push(layer.clone());
            Ok(())
        })
    }

    pub(super) fn remove_modal(&self, is_target: impl Fn(&Layer) -> bool) -> Result<()> {
        let layers: Vec<_> = self
            .modal
            .borrow()
            .iter()
            .filter(|layer| is_target(layer))
            .cloned()
            .collect();
        if layers.is_empty() {
            return Ok(());
        }
        self.while_changing_enabled(|| {
            for layer in &layers {
                self.set_focus(layer.next_focusable()?, true)?;
                self.modal.borrow_mut().retain(|modal| !Rc::ptr_eq(modal, layer));
            }
            Ok(())
        })
    }

    /// `change` の前後で、操作できるかどうかが変わったレイヤーに知らせる。
    pub(super) fn while_changing_enabled(&self, change: impl FnOnce() -> Result<()>) -> Result<()> {
        if self.enabled_checks.replace(self.enabled_checks.get() + 1) == 0 {
            for layer in self.nodes() {
                layer.was_enabled.set(layer.is_node_enabled());
            }
        }
        let result = change();
        self.enabled_checks.set(self.enabled_checks.get() - 1);
        if self.enabled_checks.get() == 0 {
            for layer in self.nodes() {
                let enabled = layer.is_node_enabled();
                if layer.was_enabled.replace(enabled) != enabled {
                    layer.fire(
                        if enabled {
                            "onNodeEnabled"
                        } else {
                            "onNodeDisabled"
                        },
                        &[],
                    )?;
                }
            }
        }
        result
    }

    pub(super) fn layer_at(
        &self,
        x: i32,
        y: i32,
        except: Option<&Layer>,
        gets_disabled: bool,
    ) -> Result<Option<Rc<Layer>>> {
        let Some(primary) = self.primary() else {
            return Ok(None);
        };
        Ok(primary.front_at(x, y, except, gets_disabled)?.flatten())
    }

    fn mouse_target(&self, x: i32, y: i32) -> Result<Option<Rc<Layer>>> {
        let captured = self.captured.borrow().clone();
        if captured.is_some() {
            Ok(captured)
        } else {
            self.layer_at(x, y, None, false)
        }
    }

    pub fn release_capture(&self) {
        self.capture_released.set(true);
        let captured = self.captured.take();
        drop(captured);
    }

    pub fn click(&self, x: i32, y: i32) -> Result<()> {
        let captured = self.captured.borrow().clone();
        match self.layer_at(x, y, None, false)? {
            Some(layer) if captured.is_some_and(|captured| Rc::ptr_eq(&captured, &layer)) => {
                layer.fire_at("onClick", (x, y), &[])
            }
            _ => Ok(()),
        }
    }

    pub fn double_click(&self, x: i32, y: i32) -> Result<()> {
        self.layer_at(x, y, None, false)?
            .map_or(Ok(()), |layer| layer.fire_at("onDoubleClick", (x, y), &[]))
    }

    pub fn mouse_down(&self, x: i32, y: i32, button: i64, shift: i64) -> Result<()> {
        self.mouse_move(x, y, shift)?;
        let Some(layer) = self.mouse_target(x, y)? else {
            self.release_capture();
            return Ok(());
        };
        self.capture_released.set(false);
        layer.fire_at("onMouseDown", (x, y), &[button.into(), shift.into()])?;
        let keeps = !self.capture_released.get();
        let is_captured = self
            .captured
            .borrow()
            .as_ref()
            .is_some_and(|captured| Rc::ptr_eq(captured, &layer));
        if !is_captured {
            self.release_capture();
            if keeps && layer.manager().is_some() {
                self.captured.replace(Some(layer));
            }
        }
        Ok(())
    }

    pub fn mouse_up(&self, x: i32, y: i32, button: i64, shift: i64) -> Result<()> {
        let Some(layer) = self.mouse_target(x, y)? else {
            return Ok(());
        };
        layer.fire_at("onMouseUp", (x, y), &[button.into(), shift.into()])?;
        if shift & MOUSE_BUTTONS == 0 {
            self.release_capture();
            self.mouse_move(x, y, shift)?;
        }
        Ok(())
    }

    pub fn mouse_move(&self, x: i32, y: i32, shift: i64) -> Result<()> {
        let has_moved = self.mouse.replace((x, y)) != (x, y);
        let same = |a: &Option<Rc<Layer>>, b: &Option<Rc<Layer>>| match (a, b) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        let mut layer = self.mouse_target(x, y)?;
        let hovered = self.hovered.borrow().clone();
        if !same(&hovered, &layer) {
            if let Some(hovered) = &hovered {
                self.hovered.replace(None);
                hovered.fire("onMouseLeave", &[])?;
                layer = self.mouse_target(x, y)?;
            }
            if let Some(entered) = &layer {
                entered.fire("onMouseEnter", &[])?;
                let changed = self.mouse_target(x, y)?;
                if !same(&changed, &layer) {
                    entered.fire("onMouseLeave", &[])?;
                    changed
                        .as_ref()
                        .map_or(Ok(()), |changed| changed.fire("onMouseEnter", &[]))?;
                    layer = changed;
                }
            }
            self.hovered.replace(layer.clone());
            self.show_cursor(layer.as_deref());
            self.show_hint(layer.as_deref());
        }
        match layer.filter(|_| has_moved) {
            Some(layer) => layer.fire_at("onMouseMove", (x, y), &[shift.into()]),
            None => Ok(()),
        }
    }

    pub fn mouse_leave(&self) -> Result<()> {
        if self.captured.borrow().is_none() {
            self.mouse_move(-1, -1, 0)
        } else {
            Ok(())
        }
    }

    /// レイヤーが動いたときに、マウスの下のレイヤーを調べ直す。
    pub fn recheck_mouse(&self) -> Result<()> {
        let (x, y) = self.mouse.get();
        self.mouse_move(x, y, 0)
    }

    pub(super) fn show_cursor(&self, layer: Option<&Layer>) {
        let Some(tree_owner) = self.tree_owner() else {
            return;
        };
        let cursor = layer.map_or(0, |layer| {
            let own = std::iter::once(layer.shared()).chain(layer.ancestors());
            own.map(|layer| layer.cursor.get())
                .find(|&cursor| cursor != 0)
                .unwrap_or(0)
        });
        tree_owner.set_cursor(cursor);
    }

    fn show_hint(&self, layer: Option<&Layer>) {
        let Some(tree_owner) = self.tree_owner() else {
            return;
        };
        let Some(layer) = layer else {
            return tree_owner.set_hint("");
        };
        if !layer.ignores_hint.get() {
            let own = std::iter::once(layer.shared()).chain(layer.ancestors());
            let shown = own
                .take_while(|layer| !layer.is_primary())
                .find(|layer| !layer.shows_parent_hint.get());
            let shown = shown.or_else(|| self.primary());
            tree_owner.set_hint(&shown.map(|layer| layer.hint.borrow().clone()).unwrap_or_default());
        }
    }

    pub(super) fn hint_changed(&self, layer: &Layer) {
        if self
            .hovered
            .borrow()
            .as_ref()
            .is_some_and(|hovered| hovered.is_same(layer))
        {
            self.show_hint(Some(layer));
        }
    }

    pub fn touch(&self, event: &str, (x, y): (f64, f64), (width, height): (f64, f64), id: i64) -> Result<()> {
        let is_down = event == "onTouchDown";
        if is_down {
            self.release_touch(Some(id));
        }
        let point = (x as i32, y as i32);
        let captured = self
            .touched
            .borrow()
            .iter()
            .find(|(known, _)| *known == id)
            .map(|(_, layer)| layer.clone());
        let Some(layer) = captured.map_or_else(
            || self.layer_at(point.0, point.1, None, false),
            |layer| Ok(Some(layer)),
        )?
        else {
            return Ok(());
        };
        let (left, top) = layer.offset_from_primary();
        self.touching.set(is_down.then_some(id));
        let args = [
            (x - f64::from(left)).into(),
            (y - f64::from(top)).into(),
            width.into(),
            height.into(),
            id.into(),
        ];
        layer.fire(event, &args)?;
        if is_down && self.touching.take() == Some(id) {
            self.touched.borrow_mut().push((id, layer));
        } else if event == "onTouchUp" {
            self.release_touch(Some(id));
        }
        Ok(())
    }

    /// `None` なら、すべての指を解放する。
    pub(super) fn release_touch(&self, id: Option<i64>) {
        let is_target = |known: i64| id.is_none_or(|id| id == known);
        self.touched.borrow_mut().retain(|(known, _)| !is_target(*known));
        self.touching
            .set(self.touching.get().filter(|&known| !is_target(known)));
    }

    /// 2 本以上の指での操作は、フォーカスのあるレイヤーに知らせる。
    pub fn gesture(&self, event: &str, args: &[Value]) -> Result<()> {
        self.focused().map_or(Ok(()), |layer| layer.fire(event, args))
    }

    pub(super) fn cursor_changed(&self, layer: &Layer) {
        let is_hovered = self
            .hovered
            .borrow()
            .as_ref()
            .is_some_and(|hovered| hovered.is_inside(layer));
        if is_hovered {
            let hovered = self.hovered.borrow().clone();
            self.show_cursor(hovered.as_deref());
        }
    }

    pub fn mouse(&self) -> (i32, i32) {
        self.mouse.get()
    }

    pub fn wheel(&self, shift: i64, delta: i32, x: i32, y: i32) -> Result<()> {
        let args = [shift.into(), delta.into(), x.into(), y.into()];
        self.focused()
            .map_or(Ok(()), |layer| layer.fire("onMouseWheel", &args))
    }

    pub fn key(&self, event: &str, key: i64, shift: i64) -> Result<()> {
        match (self.focused(), self.primary()) {
            (Some(focused), _) => focused.fire(event, &[key.into(), shift.into(), true.into()]),
            (None, Some(primary)) if event == "onKeyDown" => primary.default_key_down(key, shift),
            (None, Some(primary)) => primary.default_key_up(key, shift),
            _ => Ok(()),
        }
    }

    pub fn key_press(&self, text: &str) -> Result<()> {
        match (self.focused(), self.primary()) {
            (Some(focused), _) => focused.fire("onKeyPress", &[text.into(), true.into()]),
            (None, Some(primary)) => primary.default_key_press(text),
            _ => Ok(()),
        }
    }
}

impl Layer {
    /// 日本語入力を使うレイヤーなら、文字を入れる位置。
    pub fn text_input_area(&self) -> Option<Rect> {
        const DISABLED: i64 = 0;
        if self.ime_mode.get() == DISABLED {
            return None;
        }
        let (left, top) = self.offset_from_primary();
        let (x, y) = self.attention.get();
        Some(Rect::new(left + x, top + y, 1, self.height.get() - y))
    }

    /// 最上位の座標で起きた出来事を、自身の座標にして送る。
    fn fire_at(&self, event: &str, (x, y): (i32, i32), rest: &[Value]) -> Result<()> {
        let mut chain: Vec<_> = std::iter::once(self.shared()).chain(self.ancestors()).collect();
        chain.pop();
        let (x, y) = chain
            .iter()
            .rev()
            .fold((x, y), |position, layer| layer.parent_to_local(position));
        let mut args = vec![Value::from(x), Value::from(y)];
        args.extend_from_slice(rest);
        self.fire(event, &args)
    }

    fn hits(&self, x: i32, y: i32) -> Result<bool> {
        if !self.bounds().contains(x, y) {
            return Ok(false);
        }
        let (image_x, image_y) = (x - self.image_left.get(), y - self.image_top.get());
        let is_hit = if self.hits_province.get() {
            self.province
                .borrow()
                .as_ref()
                .and_then(|province| province.get(image_x, image_y))
                .unwrap_or(0)
                != 0
        } else {
            let alpha = self.image.pixel(image_x, image_y).map(|pixel| pixel >> 24);
            alpha.map_or(self.hit_threshold.get() <= 0, |alpha| {
                alpha as i32 >= self.hit_threshold.get()
            })
        };
        if !is_hit {
            return Ok(false);
        }
        self.hit_result.set(true);
        self.fire("onHitTest", &[x.into(), y.into(), true.into()])?;
        Ok(self.hit_result.get())
    }

    /// 手前から探す。操作できないレイヤーに当たったら、中身のない `Some` を返す。
    pub(super) fn front_at(
        &self,
        x: i32,
        y: i32,
        except: Option<&Layer>,
        gets_disabled: bool,
    ) -> Result<Found> {
        if !self.visible.get() || !self.bounds().contains(x, y) && !self.is_primary() {
            return Ok(None);
        }
        for child in self.children().iter().rev() {
            let (x, y) = child.parent_to_local((x, y));
            let found = child.front_at(x, y, except, gets_disabled)?;
            if found.is_some() {
                return Ok(found);
            }
        }
        if except.is_some_and(|except| self.is_same(except)) || !self.hits(x, y)? {
            return Ok(None);
        }
        Ok(Some(
            (gets_disabled || self.is_node_enabled()).then(|| self.shared()),
        ))
    }

    pub(super) fn is_node_enabled(&self) -> bool {
        let is_blocked = self.manager().is_some_and(|manager| manager.is_blocked(self));
        self.enabled.get() && self.ancestors().all(|layer| layer.enabled.get()) && !is_blocked
    }

    pub(super) fn is_node_focusable(&self) -> bool {
        self.focusable.get() && !self.is_shut_down.get() && self.is_node_visible() && self.is_node_enabled()
    }

    fn neighbor_focusable(&self, is_next: bool, event: &str) -> Result<Option<Rc<Layer>>> {
        let nodes = self.manager().map(|manager| manager.nodes()).unwrap_or_default();
        let position = nodes.iter().position(|layer| self.is_same(layer));
        let found = position.and_then(|position| {
            let count = nodes.len();
            let step = |distance: usize| {
                if is_next {
                    position + distance
                } else {
                    position + count - distance
                }
            };
            let mut others = (1..count).map(|distance| &nodes[step(distance) % count]);
            others
                .find(|layer| layer.is_node_focusable() && layer.joins_focus_chain.get())
                .cloned()
        });
        let value = found
            .as_ref()
            .map_or(Value::from(None), |layer| layer.owner_value());
        self.focus_result.replace(found);
        self.fire(event, &[value])?;
        Ok(self.focus_result.take())
    }

    pub(super) fn next_focusable(&self) -> Result<Option<Rc<Layer>>> {
        self.neighbor_focusable(true, "onSearchNextFocusable")
    }

    pub(super) fn previous_focusable(&self) -> Result<Option<Rc<Layer>>> {
        self.neighbor_focusable(false, "onSearchPrevFocusable")
    }

    pub(super) fn set_focusable(&self, focusable: bool) -> Result<()> {
        let was_focusable = self.is_node_focusable();
        self.focusable.set(focusable);
        let Some(manager) = self.manager().filter(|_| was_focusable && !focusable) else {
            return Ok(());
        };
        if manager.focused().is_some_and(|focused| self.is_same(&focused)) {
            manager.set_focus(self.next_focusable()?, true)?;
        }
        Ok(())
    }

    pub(super) fn set_enabled(&self, enabled: bool) -> Result<()> {
        if self.enabled.get() == enabled {
            return Ok(());
        }
        let Some(manager) = self.manager() else {
            self.enabled.set(enabled);
            return Ok(());
        };
        manager.while_changing_enabled(|| {
            self.enabled.set(enabled);
            if enabled { Ok(()) } else { manager.blur_tree(self) }
        })
    }

    fn enabled_parent(&self) -> Option<Rc<Layer>> {
        self.parent().filter(|parent| parent.is_node_enabled())
    }

    pub(super) fn default_key_down(&self, key: i64, shift: i64) -> Result<()> {
        let Some(manager) = self.manager() else {
            return Ok(());
        };
        let modifiers = shift & MODIFIERS;
        match key {
            key::TAB | key::RIGHT | key::DOWN if modifiers == 0 => manager.focus_neighbor(true).map(drop),
            key::TAB if modifiers == SHIFT => manager.focus_neighbor(false).map(drop),
            key::LEFT | key::UP => manager.focus_neighbor(false).map(drop),
            key::RETURN | key::ESCAPE if modifiers == 0 => self.enabled_parent().map_or(Ok(()), |parent| {
                parent.fire("onKeyDown", &[key.into(), shift.into(), true.into()])
            }),
            _ => Ok(()),
        }
    }

    pub(super) fn default_key_up(&self, key: i64, shift: i64) -> Result<()> {
        match self.enabled_parent() {
            Some(parent) if matches!(key, key::RETURN | key::ESCAPE) && shift & MODIFIERS == 0 => {
                parent.fire("onKeyUp", &[key.into(), shift.into(), true.into()])
            }
            _ => Ok(()),
        }
    }

    pub(super) fn default_key_press(&self, text: &str) -> Result<()> {
        match self.enabled_parent() {
            Some(parent) if matches!(text, "\r" | "\u{1b}") => {
                parent.fire("onKeyPress", &[text.into(), true.into()])
            }
            _ => Ok(()),
        }
    }
}
