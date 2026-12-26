//! ゲームの画面の上に描くダイアログ。Windows のテンプレートと同じ部品を並べる。

mod control;
mod files;
mod floating;
mod message;
mod view;

use std::{cell::RefCell, collections::VecDeque};

use krkrz_graphics::Rect;

pub use control::{Align, Control, Kind};
pub use files::choose_file;
pub use floating::Floating;
pub use message::{ask, ask_message};
use view::View;

use crate::{
    engine::engine,
    menu::{Look, to_display},
    native::window::Front,
    platform::{CursorShape, Display, Input, MouseButton, Picture, WindowChange},
    text_box::{self, Request, label_font},
};

pub const ACCEPTED: i64 = 1;
pub const CANCELLED: i64 = 2;

const DOUBLE_CLICK_TIME: u64 = 500;
const WHEEL_STEP: i32 = 120;
const WHEEL_ROWS: isize = 3;
/// つまみを、キーで動かせる回数の目安。
const SLIDER_STEPS: i64 = 20;

mod key {
    pub const TAB: u16 = 0x09;
    pub const ENTER: u16 = 0x0d;
    pub const SHIFT: u16 = 0x10;
    pub const ESCAPE: u16 = 0x1b;
    pub const SPACE: u16 = 0x20;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
}

/// `Event::Command` で、部品に起きたこと。
mod notice {
    pub const CLICKED: i64 = 0;
    pub const SELECTED: i64 = 1;
    pub const DOUBLE_CLICKED: i64 = 2;
    pub const EDITED: i64 = 0x300;
}

/// `Event::Scroll` で、つまみに起きたこと。
mod scroll {
    pub const TRACKING: i64 = 5;
    pub const FINISHED: i64 = 8;
}

/// ダイアログの持ち主に知らせること。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Command { id: i64, notice: i64 },
    Scroll { id: i64, notice: i64, position: i64 },
}

/// 開いているドロップダウン。
struct Opened {
    index: usize,
    top: usize,
    pointed: Option<usize>,
}

/// 押したまま動かしているもの。
enum Drag {
    /// 表題をつかんで動かしているダイアログと、つかんだ場所の、左上からの距離。
    Panel((i32, i32)),
    Slider(usize),
    /// 送るための帯。
    Bar(usize),
    /// 指で送っている一覧と、基準の高さ。
    Rows {
        index: usize,
        y: i32,
        has_scrolled: bool,
    },
}

pub struct Dialog {
    pub title: String,
    /// ダイアログ用の単位で表した、中の大きさ。
    pub size: (i32, i32),
    pub point_size: i32,
    pub controls: Vec<Control>,
    /// 画面の中央からずらした距離。
    offset: (i32, i32),
    focus: Option<usize>,
    pointer: Option<(i32, i32)>,
    pressed: Option<usize>,
    drag: Option<Drag>,
    opened: Option<Opened>,
    /// 最後に押した一覧の行と時刻。
    last_press: Option<(usize, usize, u64)>,
    events: VecDeque<Event>,
    /// 文字の入力を始める欄。
    editing: Option<usize>,
    is_changed: bool,
    is_waiting: bool,
    is_woken: bool,
}

impl Dialog {
    pub fn new(title: &str, size: (i32, i32), point_size: i32, controls: Vec<Control>) -> Self {
        Self {
            title: title.into(),
            size,
            point_size: point_size.max(1),
            controls,
            offset: (0, 0),
            focus: None,
            pointer: None,
            pressed: None,
            drag: None,
            opened: None,
            last_press: None,
            events: VecDeque::new(),
            editing: None,
            is_changed: true,
            is_waiting: false,
            is_woken: false,
        }
    }

    /// 部品を変えるために取り出す。
    pub fn find(&mut self, id: i64) -> Option<&mut Control> {
        self.is_changed = true;
        self.controls.iter_mut().find(|control| control.id == id)
    }

    pub fn focus(&mut self, id: i64) {
        let index = self.controls.iter().position(|control| control.id == id);
        self.focus = index.filter(|index| self.controls[*index].can_operate());
        self.is_changed = true;
    }

    fn command(&mut self, id: i64, notice: i64) {
        self.events.push_back(Event::Command { id, notice });
    }

    fn notify(&mut self, index: usize, notice: i64) {
        self.command(self.controls[index].id, notice);
    }

    fn move_focus(&mut self, is_forward: bool) {
        let count = self.controls.len();
        let start = self
            .focus
            .unwrap_or(if is_forward { count.wrapping_sub(1) } else { 0 });
        let step = |distance: usize| (start + if is_forward { distance } else { count - distance }) % count;
        self.focus = (1..=count)
            .map(step)
            .find(|index| self.controls[*index].can_operate())
            .or(self.focus);
    }

    /// 同じ組のラジオボタンのうち、`index` だけに印を付ける。
    fn choose_radio(&mut self, index: usize) {
        let starts = |control: &Control| control.starts_group;
        let start = self.controls[..=index].iter().rposition(starts).unwrap_or(0);
        let end = self.controls[index + 1..].iter().position(starts);
        let end = end.map_or(self.controls.len(), |end| index + 1 + end);
        for (offset, control) in self.controls[start..end].iter_mut().enumerate() {
            if matches!(control.kind, Kind::Radio { .. }) {
                control.is_checked = start + offset == index;
            }
        }
    }

    /// ボタンを押したときや、欄を選んだときの動き。
    fn activate(&mut self, index: usize) {
        match self.controls[index].kind {
            Kind::Check { is_automatic } => {
                let control = &mut self.controls[index];
                control.is_checked ^= is_automatic;
            }
            Kind::Radio { is_automatic: true } => self.choose_radio(index),
            Kind::Button { .. } | Kind::Radio { .. } => {}
            Kind::Choice => return self.open_choice(index),
            Kind::Field {
                is_read_only: false, ..
            } => {
                self.editing = Some(index);
                return;
            }
            _ => return,
        }
        self.notify(index, notice::CLICKED);
    }

    fn open_choice(&mut self, index: usize) {
        let control = &self.controls[index];
        if !control.items.is_empty() {
            self.opened = Some(Opened {
                index,
                top: control.current.unwrap_or(0),
                pointed: control.current,
            });
        }
    }

    fn choose(&mut self, item: Option<usize>) {
        let Some(opened) = self.opened.take() else { return };
        let control = &mut self.controls[opened.index];
        if item.is_some() && control.current != item {
            control.current = item;
            self.notify(opened.index, notice::SELECTED);
        }
    }

    fn slide(&mut self, index: usize, position: i64, notice: i64) {
        let control = &mut self.controls[index];
        let before = control.position;
        control.slide_to(position);
        let (id, position) = (control.id, control.position);
        if position != before || notice == scroll::FINISHED {
            self.events.push_back(Event::Scroll { id, notice, position });
        }
    }

    /// 送れる行の、全体の数と見える数。
    fn rows(&self, view: &View, index: usize) -> Option<(usize, usize)> {
        let control = &self.controls[index];
        let count = match control.kind {
            Kind::List { .. } => control.items.len(),
            Kind::Field {
                is_multiline: true, ..
            } => view.field_lines(control).len(),
            _ => return None,
        };
        Some((count, view.shown_rows(control)))
    }

    fn scroll_to(&mut self, view: &View, index: usize, top: isize) {
        if let Some((count, shown)) = self.rows(view, index) {
            self.controls[index].top = (top.max(0) as usize).min(count.saturating_sub(shown));
        }
    }

    fn scroll(&mut self, view: &View, index: usize, rows: isize) {
        self.scroll_to(view, index, self.controls[index].top as isize + rows);
    }

    /// 帯の上の高さに合わせて送る。
    fn scroll_with_bar(&mut self, view: &View, index: usize, y: i32) {
        if let Some((count, shown)) = self.rows(view, index) {
            let area = view.area(&self.controls[index]);
            let row = i64::from(y - area.top) * count as i64 / i64::from(area.height().max(1));
            self.scroll_to(view, index, row as isize - shown as isize / 2);
        }
    }

    fn select_row(&mut self, index: usize, item: usize) {
        let control = &mut self.controls[index];
        if item >= control.items.len() {
            return;
        }
        control.current = Some(item);
        if let Kind::List { is_multiple: true } = control.kind {
            control.marks[item] ^= true;
        }
        let now = engine().platform.now();
        let is_double = self
            .last_press
            .is_some_and(|(last, row, time)| (last, row) == (index, item) && now - time < DOUBLE_CLICK_TIME);
        self.last_press = (!is_double).then_some((index, item, now));
        self.notify(index, notice::SELECTED);
        if is_double {
            self.notify(index, notice::DOUBLE_CLICKED);
        }
    }

    fn row_at(&self, view: &View, index: usize, y: i32) -> usize {
        let control = &self.controls[index];
        control.top + ((y - view.area(control).top - 1).max(0) / view.row_height()) as usize
    }

    fn control_at(&self, view: &View, x: i32, y: i32) -> Option<usize> {
        self.controls
            .iter()
            .rposition(|control| control.can_operate() && view.area(control).contains(x, y))
    }

    /// 開いているドロップダウンの、位置に当たる項目。
    fn choice_at(&self, view: &View, x: i32, y: i32) -> Option<usize> {
        let opened = self.opened.as_ref()?;
        let control = &self.controls[opened.index];
        let (area, _) = view.choice_list(control);
        let item = opened.top + ((y - area.top - 1).max(0) / view.row_height()) as usize;
        (area.contains(x, y) && item < control.items.len()).then_some(item)
    }

    fn scroll_choice(&mut self, view: &View, rows: isize) {
        if let Some(opened) = &mut self.opened {
            let control = &self.controls[opened.index];
            let last = control.items.len() - view.choice_list(control).1;
            opened.top = opened.top.saturating_add_signed(rows).min(last);
        }
    }

    fn press(&mut self, view: &View, (x, y): (i32, i32), is_touch: bool) {
        if self.opened.is_some() {
            let item = self.choice_at(view, x, y);
            if item.is_none() {
                self.choose(None);
            } else if is_touch {
                self.drag = Some(Drag::Rows {
                    index: usize::MAX,
                    y,
                    has_scrolled: false,
                });
            }
            return;
        }
        if view.close_button().contains(x, y) {
            return self.command(CANCELLED, notice::CLICKED);
        }
        if view.title().contains(x, y) {
            self.drag = Some(Drag::Panel((x - view.panel.left, y - view.panel.top)));
            return;
        }
        let Some(index) = self.control_at(view, x, y) else {
            return;
        };
        self.focus = Some(index);
        let control = &self.controls[index];
        let area = view.area(control);
        match control.kind {
            Kind::Slider => {
                self.drag = Some(Drag::Slider(index));
                self.slide(
                    index,
                    view.slider_value(&self.controls[index], x),
                    scroll::TRACKING,
                );
            }
            Kind::List { .. }
            | Kind::Field {
                is_multiline: true, ..
            } => {
                let overflows = self.rows(view, index).is_some_and(|(count, shown)| count > shown);
                if overflows && view.scroll_bar(area).contains(x, y) {
                    self.drag = Some(Drag::Bar(index));
                    self.scroll_with_bar(view, index, y);
                } else if is_touch {
                    self.drag = Some(Drag::Rows {
                        index,
                        y,
                        has_scrolled: false,
                    });
                } else {
                    self.press_row(view, index, y);
                }
            }
            _ => self.pressed = Some(index),
        }
    }

    /// 一覧なら行を選び、文字の欄なら入力を始める。
    fn press_row(&mut self, view: &View, index: usize, y: i32) {
        match self.controls[index].kind {
            Kind::List { .. } => self.select_row(index, self.row_at(view, index, y)),
            _ => self.pressed = Some(index),
        }
    }

    fn point(&mut self, view: &View, x: i32, y: i32) {
        self.pointer = Some((x, y));
        let item = self.choice_at(view, x, y);
        if let Some(opened) = &mut self.opened {
            opened.pointed = item.or(opened.pointed);
        }
        match self.drag {
            Some(Drag::Panel((left, top))) => self.offset = view.offset_for((x - left, y - top)),
            Some(Drag::Slider(index)) => {
                self.slide(
                    index,
                    view.slider_value(&self.controls[index], x),
                    scroll::TRACKING,
                );
            }
            Some(Drag::Bar(index)) => self.scroll_with_bar(view, index, y),
            Some(Drag::Rows {
                index,
                y: start,
                has_scrolled,
            }) => {
                let rows = (start - y) / view.row_height();
                if rows != 0 {
                    if self.opened.is_some() {
                        self.scroll_choice(view, rows as isize);
                    } else {
                        self.scroll(view, index, rows as isize);
                    }
                }
                self.drag = Some(Drag::Rows {
                    index,
                    y: start - rows * view.row_height(),
                    has_scrolled: has_scrolled || rows != 0,
                });
            }
            None => {}
        }
    }

    fn release(&mut self, view: &View, x: i32, y: i32) {
        let is_scrolled = match self.drag.take() {
            Some(Drag::Slider(index)) => {
                return self.slide(index, self.controls[index].position, scroll::FINISHED);
            }
            Some(Drag::Bar(_) | Drag::Panel(_)) => return,
            Some(Drag::Rows {
                index, has_scrolled, ..
            }) => {
                if !has_scrolled && self.opened.is_none() {
                    self.press_row(view, index, y);
                }
                has_scrolled
            }
            None => false,
        };
        if self.opened.is_some() {
            if let Some(item) = self.choice_at(view, x, y).filter(|_| !is_scrolled) {
                self.choose(Some(item));
            }
            return;
        }
        if let Some(index) = self.pressed.take()
            && self.control_at(view, x, y) == Some(index)
        {
            self.activate(index);
        }
    }

    fn turn_wheel(&mut self, view: &View, (x, y): (i32, i32), delta: i32) {
        let rows = -(delta / WHEEL_STEP) as isize * WHEEL_ROWS;
        if self.opened.is_some() {
            self.scroll_choice(view, rows);
        } else if let Some(index) = self.control_at(view, x, y) {
            self.scroll(view, index, rows);
        }
    }

    fn press_key_in_choice(&mut self, view: &View, key: u16) {
        let Some(opened) = &mut self.opened else { return };
        let control = &self.controls[opened.index];
        match key {
            key::ENTER | key::SPACE => {
                let item = opened.pointed;
                self.choose(item);
            }
            key::ESCAPE | key::TAB => self.choose(None),
            key::UP | key::DOWN => {
                let step = if key == key::DOWN { 1 } else { -1 };
                let item = opened.pointed.map_or(0, |item| item.saturating_add_signed(step));
                let item = item.min(control.items.len() - 1);
                let shown = view.choice_list(control).1;
                opened.pointed = Some(item);
                opened.top = opened.top.min(item).max((item + 1).saturating_sub(shown));
            }
            _ => {}
        }
    }

    fn press_arrow(&mut self, view: &View, index: usize, is_forward: bool) {
        let step = if is_forward { 1 } else { -1 };
        let control = &mut self.controls[index];
        match control.kind {
            Kind::Slider => {
                let span = control.range.1 - control.range.0;
                let position = control.position + (span / SLIDER_STEPS).max(1) * step as i64;
                self.slide(index, position, scroll::TRACKING);
                self.slide(index, position, scroll::FINISHED);
            }
            Kind::Choice => {
                let item = control
                    .current
                    .map_or(0, |current| current.saturating_add_signed(step));
                let item = Some(item).filter(|item| *item < control.items.len());
                if item.is_some() && item != control.current {
                    control.current = item;
                    self.notify(index, notice::SELECTED);
                }
            }
            Kind::List { is_multiple: false } => {
                let item = control
                    .current
                    .map_or(0, |current| current.saturating_add_signed(step));
                if item < control.items.len() && control.current != Some(item) {
                    control.current = Some(item);
                    let shown = view.shown_rows(control);
                    control.top = control.top.min(item).max((item + 1).saturating_sub(shown));
                    self.notify(index, notice::SELECTED);
                }
            }
            Kind::List { .. } | Kind::Field { .. } => self.scroll(view, index, step),
            _ => self.move_focus(is_forward),
        }
    }

    fn press_key(&mut self, view: &View, key: u16) {
        if self.opened.is_some() {
            return self.press_key_in_choice(view, key);
        }
        let focus = self.focus.filter(|index| self.controls[*index].can_operate());
        match key {
            key::ESCAPE => self.command(CANCELLED, notice::CLICKED),
            key::TAB => self.move_focus(!engine().is_key_down(key::SHIFT)),
            key::ENTER => {
                let is_button = |index: &usize| matches!(self.controls[*index].kind, Kind::Button { .. });
                let is_default = |control: &Control| control.kind == Kind::Button { is_default: true };
                let default = || self.controls.iter().position(is_default);
                match focus.filter(is_button).or_else(default) {
                    Some(index) if self.controls[index].can_operate() => self.activate(index),
                    Some(_) => {}
                    None => self.command(ACCEPTED, notice::CLICKED),
                }
            }
            key::SPACE => {
                if let Some(index) = focus {
                    self.activate(index);
                }
            }
            key::UP | key::LEFT | key::DOWN | key::RIGHT => {
                if let Some(index) = focus {
                    self.press_arrow(view, index, matches!(key, key::DOWN | key::RIGHT));
                }
            }
            _ => {}
        }
    }

    fn receive(&mut self, view: &View, input: Input, is_touch: bool) {
        match input {
            Input::MouseMove { x, y } => self.point(view, x, y),
            Input::MouseDown {
                x,
                y,
                button: MouseButton::Left,
            } => {
                self.pointer = Some((x, y));
                self.press(view, (x, y), is_touch);
            }
            Input::MouseUp {
                x,
                y,
                button: MouseButton::Left,
            } => {
                self.release(view, x, y);
                if is_touch {
                    self.pointer = None;
                }
            }
            Input::MouseLeave => self.pointer = None,
            Input::Wheel { x, y, delta } => self.turn_wheel(view, (x, y), delta),
            Input::KeyDown { key, .. } => self.press_key(view, key),
            Input::Back => self.command(CANCELLED, notice::CLICKED),
            Input::Close => {
                engine().terminate();
                self.command(CANCELLED, notice::CLICKED);
            }
            input @ (Input::Suspend | Input::Activate(_)) => engine().inputs.borrow_mut().push(input),
            _ => {}
        }
    }

    /// 位置が、ダイアログか、開いているドロップダウンの上にあるかどうか。
    fn covers(&self, view: &View, x: i32, y: i32) -> bool {
        let opened = self.opened.as_ref().map(|opened| &self.controls[opened.index]);
        view.panel.contains(x, y) || opened.is_some_and(|control| view.choice_list(control).0.contains(x, y))
    }

    fn view(&self, display: Display, screen: (i32, i32), is_touch: bool) -> View {
        let scale = Look::for_display(display, screen.1, is_touch).scale();
        View::new(self, display.visible_size(screen), scale, label_font)
    }

    /// 待っている間なら、何も起きていなくても待ち終える。
    pub fn wake(&mut self) {
        self.is_woken = self.is_waiting;
    }
}

/// 文字は、日本語入力やスマートフォンのキーボードに対応した欄を開いて入力してもらう。
fn edit(dialog: &RefCell<Dialog>, index: usize) {
    let (title, prompt, initial, is_multiline) = {
        let dialog = dialog.borrow();
        let control = &dialog.controls[index];
        let is_label = |control: &&Control| matches!(control.kind, Kind::Label { .. } | Kind::Group);
        let label = dialog.controls[..index].iter().rfind(is_label);
        let prompt = label.map_or(String::new(), |label| label.text.clone());
        let is_multiline = matches!(
            control.kind,
            Kind::Field {
                is_multiline: true,
                ..
            }
        );
        (dialog.title.clone(), prompt, control.text.clone(), is_multiline)
    };
    let answer = text_box::ask(Request {
        caption: &title,
        prompt: &prompt,
        initial: &initial,
        is_multiline,
    });
    if let Some(answer) = answer {
        let mut dialog = dialog.borrow_mut();
        let control = &mut dialog.controls[index];
        let limited: String = answer.chars().take(control.text_limit).collect();
        control.text = limited.replace('\n', "\r\n");
        dialog.notify(index, notice::EDITED);
    }
}

/// ゲームを進めながら、何かが起きるまで待つ。表示できないときや、終了するときは `None`。
///
/// 待っている間にゲームが部品を変えてもよいように、`dialog` は使うときにだけ借りる。
pub fn wait(dialog: &RefCell<Dialog>) -> Option<Event> {
    let engine = engine();
    let platform = &engine.platform;
    let is_touch = platform.is_touch_screen();
    let mut shown = None;
    platform.change_window(WindowChange::Cursor(CursorShape::Arrow));
    dialog.borrow_mut().is_waiting = true;
    let event = loop {
        let event = dialog.borrow_mut().events.pop_front();
        if event.is_some() {
            break event;
        }
        if engine.is_terminating() || std::mem::take(&mut dialog.borrow_mut().is_woken) {
            break None;
        }
        let Some(bounds) = engine.windows.bounds() else {
            break None;
        };
        let (screen, display) = ((bounds.width(), bounds.height()), platform.display());
        let view = dialog.borrow().view(display, screen, is_touch);
        let is_moved = shown.replace((screen, display)) != Some((screen, display));
        let is_changed = std::mem::take(&mut dialog.borrow_mut().is_changed);
        // ゲームが別のものを手前に開いて閉じた後は、もう一度出す。
        if is_changed || is_moved || !engine.windows.has_front() {
            let picture = Picture::from(&view.draw(&dialog.borrow()));
            engine.windows.show_front(Front::Dialog(picture));
        }
        for input in platform.wait() {
            let mut dialog = dialog.borrow_mut();
            dialog.is_changed = true;
            dialog.receive(&view, to_display(input, display), is_touch);
        }
        let editing = dialog.borrow_mut().editing.take();
        if let Some(index) = editing {
            edit(dialog, index);
        }
        engine.advance();
    };
    dialog.borrow_mut().is_waiting = false;
    event
}

/// ダイアログを消し、ゲームの画面に戻す。
pub fn finish() {
    let engine = engine();
    engine.windows.close_front();
    engine.windows.release_buttons();
    if !engine.is_terminating() {
        engine.windows.redraw();
    }
}

/// 一覧からフォントを選んでもらう。`names` は候補。
pub fn choose_font(
    names: Vec<String>,
    current: &str,
    caption: &str,
    prompt: &str,
    sample: &str,
) -> Option<String> {
    const LIST: i64 = 100;
    const SAMPLE: i64 = 101;
    let label = |is_centered, is_sunken| Kind::Label {
        align: Align::Left,
        is_centered,
        is_sunken,
    };
    let mut list = Control::new(
        LIST,
        Kind::List { is_multiple: false },
        Rect::new(8, 20, 224, 122),
        "",
    );
    list.current = names.iter().position(|name| name == current);
    list.marks = vec![false; names.len()];
    list.items = names;
    list.top = list.current.unwrap_or(0).saturating_sub(4);
    let mut shown = Control::new(SAMPLE, label(true, true), Rect::new(8, 148, 224, 28), sample);
    shown.face = Some(current.into());
    let button = |id, is_default, left, text| {
        Control::new(
            id,
            Kind::Button { is_default },
            Rect::new(left, 182, 50, 15),
            text,
        )
    };
    let mut dialog = Dialog::new(
        caption,
        (240, 203),
        9,
        vec![
            Control::new(-1, label(true, false), Rect::new(8, 6, 224, 12), prompt),
            list,
            shown,
            button(ACCEPTED, true, 126, "OK"),
            button(CANCELLED, false, 182, "キャンセル"),
        ],
    );
    dialog.focus(LIST);
    let dialog = RefCell::new(dialog);
    let is_accepted = loop {
        match wait(&dialog) {
            Some(Event::Command {
                id: LIST,
                notice: notice::DOUBLE_CLICKED,
            }) => break true,
            Some(Event::Command { id: LIST, .. }) => {
                let mut dialog = dialog.borrow_mut();
                let name = dialog.selected_text(LIST);
                if let Some(shown) = dialog.find(SAMPLE) {
                    shown.face = name;
                }
            }
            Some(Event::Command { id: ACCEPTED, .. }) => break true,
            None | Some(Event::Command { id: CANCELLED, .. }) => break false,
            Some(_) => {}
        }
    };
    finish();
    dialog.into_inner().selected_text(LIST).filter(|_| is_accepted)
}

impl Dialog {
    /// 一覧で選ばれている項目の文字。
    fn selected_text(&mut self, id: i64) -> Option<String> {
        let control = self.find(id)?;
        control.items.get(control.current?).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn control(id: i64, kind: Kind, left: i32) -> Control {
        Control::new(id, kind, Rect::new(left, 10, 40, 40), "")
    }

    fn view(dialog: &Dialog, screen: (i32, i32), scale: f32) -> View {
        let fonts = crate::font::Fonts::default();
        View::new(dialog, screen, scale, |_| fonts.open(&Default::default()))
    }

    fn center(area: Rect) -> (i32, i32) {
        ((area.left + area.right) / 2, (area.top + area.bottom) / 2)
    }

    fn click(dialog: &mut Dialog, view: &View, index: usize) {
        let (x, y) = center(view.area(&dialog.controls[index]));
        dialog.press(view, (x, y), false);
        dialog.release(view, x, y);
    }

    #[test]
    fn chooses_one_of_a_group() {
        let radio = Kind::Radio { is_automatic: true };
        let mut controls: Vec<_> = (0..4).map(|id| control(id, radio, id as i32 * 45)).collect();
        controls[0].starts_group = true;
        controls[3].starts_group = true;
        controls[3].is_checked = true;
        let mut dialog = Dialog::new("", (200, 60), 9, controls);
        let view = view(&dialog, (1280, 720), 1.0);
        click(&mut dialog, &view, 1);
        click(&mut dialog, &view, 2);
        let checked: Vec<_> = dialog.controls.iter().map(|control| control.is_checked).collect();
        assert_eq!(checked, [false, false, true, true]);
        assert_eq!(dialog.events.len(), 2);
    }

    #[test]
    fn slides_with_the_mouse() {
        let mut dialog = Dialog::new("", (100, 60), 9, vec![control(7, Kind::Slider, 10)]);
        let view = view(&dialog, (1280, 720), 1.0);
        let area = view.area(&dialog.controls[0]);
        dialog.press(&view, center(area), false);
        dialog.point(&view, area.right + 50, area.top);
        dialog.release(&view, area.right + 50, area.top);
        let events: Vec<_> = dialog.events.drain(..).collect();
        let scroll = |notice, position| Event::Scroll {
            id: 7,
            notice,
            position,
        };
        assert_eq!(events.len(), 3);
        assert_eq!(
            events[1..],
            [scroll(scroll::TRACKING, 100), scroll(scroll::FINISHED, 100)]
        );
    }

    #[test]
    fn chooses_from_a_drop_down() {
        let mut choice = control(3, Kind::Choice, 10);
        choice.items = vec!["一".into(), "二".into(), "三".into()];
        choice.current = Some(0);
        let mut dialog = Dialog::new("", (100, 60), 9, vec![choice]);
        let view = view(&dialog, (1280, 720), 1.0);
        click(&mut dialog, &view, 0);
        let (list, shown) = view.choice_list(&dialog.controls[0]);
        assert_eq!(shown, 3);
        let y = list.bottom - 3;
        dialog.press(&view, (list.left + 5, y), false);
        dialog.release(&view, list.left + 5, y);
        assert_eq!(dialog.controls[0].current, Some(2));
        assert_eq!(dialog.events, [Event::Command { id: 3, notice: 1 }]);
        assert!(dialog.opened.is_none());
    }

    #[test]
    fn stays_on_a_small_screen() {
        let dialog = Dialog::new("", (400, 300), 9, Vec::new());
        let view = view(&dialog, (640, 360), 3.0);
        assert!(Rect::new(0, 0, 640, 360).contains_rect(&view.panel));
    }
}
