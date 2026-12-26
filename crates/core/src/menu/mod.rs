//! ゲームの画面の上に描くメニューと、メニューバー。

mod bar;
mod icon;
mod look;
mod panel;
mod tracker;

use std::cell::Cell;

use krkrz_graphics::Rect;
use krkrz_tjs2::{Error, Object, Result, Value};

pub use bar::Bar;
use icon::Icon;
pub use look::Look;

use crate::{
    engine::engine,
    native::window::Front,
    platform::{CursorShape, Display, Input, Picture, WindowChange},
};
use tracker::{Outcome, Tracker};

/// メニューの 1 項目。
#[derive(Clone)]
pub struct Entry {
    label: String,
    /// 項目を選べる文字のキーと、`label` の中での位置 (UTF-16)。
    mnemonic: Option<(u16, usize)>,
    /// 右端に書く、対応するキー。
    shortcut: String,
    is_enabled: Cell<bool>,
    is_checked: Cell<bool>,
    /// バーでは、ここから後を右に寄せる。
    is_right: bool,
    icon: Option<Icon>,
    submenu: Option<Vec<Entry>>,
    /// 選ばれたときに返す、スクリプトの項目。
    item: Value,
}

/// `&` の付いた文字を、キーで選べる文字として取り出す。`&&` は `&` そのもの。
fn parse_caption(caption: &str) -> (String, Option<(u16, usize)>) {
    let (mut label, mut mnemonic) = (String::new(), None);
    let mut characters = caption.chars();
    while let Some(character) = characters.next() {
        if character != '&' {
            label.push(character);
        } else if let Some(marked) = characters.next() {
            if marked.is_ascii_alphanumeric() {
                let key = marked.to_ascii_uppercase() as u16;
                mnemonic = mnemonic.or(Some((key, label.encode_utf16().count())));
            }
            label.push(marked);
        }
    }
    (label, mnemonic)
}

impl Entry {
    /// `[[文字, キー, 使えるか, 印があるか, 右に寄せるか, 絵の番号, 子の配列か void, 項目]…]` を読む。
    pub fn list(rows: &Value) -> Result<Vec<Self>> {
        let rows = rows.object()?.items();
        let rows = rows.ok_or_else(|| Error::message("メニューの項目が配列ではありません"))?;
        rows.borrow().iter().map(Self::read).collect()
    }

    fn read(row: &Value) -> Result<Self> {
        let fields = row.object()?.items();
        let fields = fields.ok_or_else(|| Error::message("メニューの項目が配列ではありません"))?;
        let fields = fields.borrow();
        let [caption, shortcut, enabled, checked, right, icon, children, item] = fields.as_slice() else {
            return Err(Error::message("メニューの項目の形が正しくありません"));
        };
        let (label, mnemonic) = parse_caption(&caption.string()?.to_string());
        Ok(Self {
            label,
            mnemonic,
            shortcut: shortcut.string()?.to_string(),
            is_enabled: enabled.truthy().into(),
            is_checked: checked.truthy().into(),
            is_right: right.truthy(),
            icon: Icon::from_number(icon.int()?),
            submenu: children.as_object().map(|_| Self::list(children)).transpose()?,
            item: item.clone(),
        })
    }

    fn is_separator(&self) -> bool {
        self.label == "-"
    }

    fn can_choose(&self) -> bool {
        self.is_enabled.get() && !self.is_separator()
    }

    /// 選べるかどうかと印を、スクリプトの項目の今の状態に合わせる。変わったら真を返す。
    fn refresh(&self) -> bool {
        let follow = |state: &Cell<bool>, name: &str| {
            let current = self.item.as_object().and_then(|item| item.slot(&name.into()));
            current.is_some_and(|current| state.replace(current.truthy()) != current.truthy())
        };
        let is_changed = follow(&self.is_enabled, "_enabled") | follow(&self.is_checked, "_checked");
        let children = self.submenu.iter().flatten();
        children.fold(is_changed, |is_changed, child| child.refresh() | is_changed)
    }

    /// `key` で選べる項目。
    pub fn find(entries: &[Self], key: u16) -> Option<usize> {
        let has_key = |entry: &Self| entry.mnemonic.is_some_and(|(mnemonic, _)| mnemonic == key);
        entries
            .iter()
            .position(|entry| entry.can_choose() && has_key(entry))
    }

    /// バーの上での見た目が同じかどうか。
    pub fn looks_same(&self, other: &Self) -> bool {
        let look = |entry: &Self| (entry.mnemonic, entry.is_enabled.get(), entry.is_right, entry.icon);
        self.label == other.label && look(self) == look(other)
    }
}

/// メニューを開く場所。
pub enum Start {
    /// ゲームの画像の上の位置。
    Popup((i32, i32)),
    /// バーの項目。バーを画面の外に表示しているかどうかも指定する。
    Bar { index: Option<usize>, is_outside: bool },
}

/// 入力の位置を、画面の画素で測ったものにする。
pub fn to_display(mut input: Input, display: Display) -> Input {
    if let Input::MouseMove { x, y }
    | Input::MouseDown { x, y, .. }
    | Input::MouseUp { x, y, .. }
    | Input::Wheel { x, y, .. } = &mut input
    {
        (*x, *y) = display.position((*x, *y));
    }
    input
}

/// ゲームを進めながら項目を選んでもらい、そのスクリプトの項目を返す。選ばれなければ `None`。
pub fn track(entries: &[Entry], start: Start) -> Option<Value> {
    let engine = engine();
    let platform = &engine.platform;
    if entries.is_empty() || engine.windows.is_menu_open() {
        return None;
    }
    let screen = engine.windows.bounds()?;
    let is_touch = platform.is_touch_screen();
    let display = platform.display();
    let (width, height) = display.visible_size((screen.width(), screen.height()));
    let look = Look::for_display(display, screen.height(), is_touch);
    let (bar, is_outside) = match start {
        Start::Popup(_) => (None, false),
        Start::Bar { is_outside, .. } => {
            let bar = Bar::new(entries, width, &look);
            (Some(if is_outside { bar } else { bar.inside() }), is_outside)
        }
    };
    let top = bar.as_ref().map_or(0, |bar| bar.area.bottom);
    let limit = Rect::new(0, top, width, height - top);
    let mut tracker = Tracker::new(entries, bar, limit, look, is_touch);
    match start {
        Start::Popup(position) => tracker.open_popup(display.position(position)),
        Start::Bar {
            index: Some(index), ..
        } => {
            if let Some(Outcome::Chosen(item)) = tracker.press_bar(index) {
                return Some(item);
            }
        }
        Start::Bar { index: None, .. } if is_touch => {}
        Start::Bar { index: None, .. } => tracker.select_bar(),
    }
    platform.change_window(WindowChange::Cursor(CursorShape::Arrow));
    let show = |tracker: &Tracker| {
        let (bar, overlay) = tracker.draw();
        engine.windows.show_front(Front::Menu {
            bar: bar.as_ref().filter(|_| is_outside).map(Picture::from),
            overlay: overlay.as_ref().map(Picture::from),
        });
    };
    show(&tracker);
    let mut revision = engine.windows.menu_bar.revision();
    let outcome = 'tracking: loop {
        let mut inputs = platform.wait().into_iter();
        let mut is_changed = tracker.scroll_with_arrow();
        // ゲームは、開いている間にも項目の状態を変える。
        let current = engine.windows.menu_bar.revision();
        if std::mem::replace(&mut revision, current) != current {
            is_changed |= tracker.refresh();
        }
        while let Some(input) = inputs.next() {
            is_changed = true;
            let is_leaving = matches!(
                input,
                Input::Back | Input::Close | Input::Suspend | Input::Activate(false)
            );
            let passed =
                matches!(input, Input::Close | Input::Suspend | Input::Activate(_)).then(|| input.clone());
            engine.inputs.borrow_mut().extend(passed);
            let outcome = if is_leaving {
                Some(Outcome::Cancelled)
            } else {
                tracker.receive(to_display(input, display))
            };
            if let Some(outcome) = outcome {
                engine.inputs.borrow_mut().extend(inputs);
                break 'tracking outcome;
            }
        }
        if is_changed {
            show(&tracker);
        }
        engine.advance();
        // 大きさが変わると、開いているメニューの場所が合わなくなる。
        let is_same_place = platform.display() == display && engine.windows.bounds() == Some(screen);
        if engine.is_terminating() || !engine.windows.is_menu_open() || !is_same_place {
            break Outcome::Cancelled;
        }
    };
    engine.windows.close_front();
    engine.windows.release_buttons();
    if !engine.is_terminating() {
        engine.windows.redraw();
    }
    match outcome {
        // 開いている間に、ゲームが項目をなくしていることもある。
        Outcome::Chosen(item) => Some(item).filter(|item| item.as_object().is_some_and(Object::is_valid)),
        Outcome::Cancelled => None,
    }
}

/// `ctrl+s` のような、メニューの項目に書くときのキーの名前。
pub fn shortcut_name(key: u16, is_control: bool, is_alternate: bool, is_shift: bool) -> Option<String> {
    let name = match key {
        0x30..=0x39 | 0x41..=0x5a => char::from(key as u8).to_ascii_lowercase().to_string(),
        0x70..=0x87 => format!("f{}", key - 0x6f),
        0x08 => "bksp".into(),
        0x09 => "tab".into(),
        0x0d => "enter".into(),
        0x1b => "esc".into(),
        0x20 => "space".into(),
        0x21 => "pgup".into(),
        0x22 => "pgdn".into(),
        0x23 => "end".into(),
        0x24 => "home".into(),
        0x25 => "left".into(),
        0x26 => "up".into(),
        0x27 => "right".into(),
        0x28 => "down".into(),
        0x2d => "ins".into(),
        0x2e => "del".into(),
        _ => return None,
    };
    let modifiers = [
        (is_control, "ctrl+"),
        (is_alternate, "alt+"),
        (is_shift, "shift+"),
    ];
    let modifiers: String = modifiers
        .into_iter()
        .filter(|(is_down, _)| *is_down)
        .map(|(_, name)| name)
        .collect();
    Some(modifiers + &name)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn entry(label: &str) -> Entry {
        Entry {
            label: label.into(),
            mnemonic: None,
            shortcut: String::new(),
            is_enabled: true.into(),
            is_checked: false.into(),
            is_right: false,
            icon: None,
            submenu: None,
            item: Value::Void,
        }
    }

    #[test]
    fn reads_captions() {
        assert_eq!(
            parse_caption("ファイル(&F)"),
            ("ファイル(F)".into(), Some((0x46, 5)))
        );
        assert_eq!(parse_caption("A && B"), ("A & B".into(), None));
        assert_eq!(parse_caption("-"), ("-".into(), None));
    }

    #[test]
    fn names_shortcuts() {
        assert_eq!(shortcut_name(0x53, true, false, true).unwrap(), "ctrl+shift+s");
        assert_eq!(shortcut_name(0x74, false, false, false).unwrap(), "f5");
        assert_eq!(shortcut_name(0x10, false, false, true), None);
    }
}
