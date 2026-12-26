//! 開いているメニューの操作。

use krkrz_graphics::{Bitmap, Rect};
use krkrz_tjs2::Value;

use super::{Bar, Entry, Look, panel::Panel};
use crate::platform::Input;

mod key {
    pub const ENTER: u16 = 0x0d;
    pub const ESCAPE: u16 = 0x1b;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const F10: u16 = 0x79;
}

/// 矢印に乗っている間、1 行送るまでの画面更新の回数。
const SCROLL_INTERVAL: u32 = 4;
const WHEEL_STEP: i32 = 120;

pub enum Outcome {
    Chosen(Value),
    Cancelled,
}

pub struct Tracker<'a> {
    entries: &'a [Entry],
    bar: Option<Bar>,
    /// 選んでいるバーの項目。`panels` があれば、その項目を開いている。
    opened: Option<usize>,
    /// 開いているメニュー。後のものほど、階層が深い。
    panels: Vec<Panel<'a>>,
    /// メニューを置ける範囲。位置はすべて、ゲームの画像の左上から、画面の画素で測る。
    limit: Rect,
    look: Look,
    pointer: Option<(i32, i32)>,
    /// 開くときに押したボタンを離しただけでは、選んだことにしない。
    is_armed: bool,
    is_touch: bool,
    /// 指で送っているときの、基準の高さと、送ったかどうか。
    drag: Option<(i32, bool)>,
    ticks: u32,
}

impl<'a> Tracker<'a> {
    pub fn new(entries: &'a [Entry], bar: Option<Bar>, limit: Rect, look: Look, is_touch: bool) -> Self {
        Self {
            entries,
            bar,
            opened: None,
            panels: Vec::new(),
            limit,
            look,
            pointer: None,
            is_armed: false,
            is_touch,
            drag: None,
            ticks: 0,
        }
    }

    pub fn open_popup(&mut self, position: (i32, i32)) {
        self.panels = vec![Panel::new(self.entries, position, None, self.limit, &self.look)];
    }

    /// バーの項目を開く。子のない項目なら、それを選んだことにする。
    pub fn press_bar(&mut self, index: usize) -> Option<Outcome> {
        let entry = self.entries.get(index).filter(|entry| entry.can_choose())?;
        let Some(children) = &entry.submenu else {
            return Some(Outcome::Chosen(entry.item.clone()));
        };
        let cell = self.bar.as_ref()?.cells[index];
        let position = (cell.left, cell.bottom);
        self.panels = vec![Panel::new(children, position, None, self.limit, &self.look)];
        self.opened = Some(index);
        None
    }

    /// バーの最初の項目を、開かずに選ぶ。
    pub fn select_bar(&mut self) {
        self.opened = self.entries.iter().position(Entry::can_choose);
    }

    /// 選んでいるバーの項目を、キーで開く。
    fn open_selected(&mut self) -> Option<Outcome> {
        let outcome = self.press_bar(self.opened?);
        self.select_first();
        outcome
    }

    fn move_on_bar(&mut self, is_right: bool) {
        let count = self.entries.len();
        let Some(start) = self.opened else { return };
        let step = |distance: usize| (start + if is_right { distance } else { count - distance }) % count;
        let is_open = !self.panels.is_empty();
        let can_move = |index: &usize| {
            let entry = &self.entries[*index];
            entry.can_choose() && (entry.submenu.is_some() || !is_open)
        };
        let Some(index) = (1..count).map(step).find(can_move) else {
            return;
        };
        self.opened = Some(index);
        if is_open {
            self.open_selected();
        }
    }

    fn select_first(&mut self) {
        if let Some(panel) = self.panels.last_mut() {
            panel.move_selection(true);
        }
    }

    /// `depth` 番目のメニューで選んでいる項目の、子を開く。
    fn open_child(&mut self, depth: usize) -> bool {
        self.panels.truncate(depth + 1);
        let panel = &self.panels[depth];
        let Some((index, row)) = panel.selected.and_then(|index| Some((index, panel.row(index)?))) else {
            return false;
        };
        let entries: &'a [Entry] = panel.entries;
        let Some(children) = &entries[index].submenu else {
            return false;
        };
        let position = (panel.area.right - 2, row.top - 1);
        let other_right = Some(panel.area.left + 2);
        let child = Panel::new(children, position, other_right, self.limit, &self.look);
        self.panels.push(child);
        true
    }

    fn panel_at(&self, x: i32, y: i32) -> Option<usize> {
        self.panels.iter().rposition(|panel| panel.area.contains(x, y))
    }

    fn cell_at(&self, x: i32, y: i32) -> Option<usize> {
        self.bar.as_ref()?.cell_at(x, y)
    }

    fn point(&mut self, x: i32, y: i32) {
        if self
            .pointer
            .replace((x, y))
            .is_some_and(|before| before != (x, y))
        {
            self.is_armed = true;
        }
        if let Some(depth) = self.panel_at(x, y) {
            let selected = self.panels[depth].item_at(x, y);
            let is_open = self.panels.len() > depth + 1;
            if selected.is_some() && (self.panels[depth].selected != selected || !is_open) {
                self.panels[depth].selected = selected;
                self.open_child(depth);
            }
        } else if let Some(index) = self.cell_at(x, y)
            && self.opened.is_some_and(|opened| opened != index)
        {
            if self.panels.is_empty() {
                if self.entries[index].can_choose() {
                    self.opened = Some(index);
                }
            } else if self.entries[index].submenu.is_some() {
                self.press_bar(index);
            }
        }
    }

    /// 指で上下に動かして、メニューを送る。
    fn drag(&mut self, x: i32, y: i32) -> bool {
        let (Some((start, has_scrolled)), Some(depth)) = (self.drag, self.panel_at(x, y)) else {
            return false;
        };
        let panel = &mut self.panels[depth];
        let height = panel.row_height();
        let rows = (start - y) / height;
        if rows != 0 && panel.scroll(rows as isize) {
            panel.selected = None;
            self.panels.truncate(depth + 1);
            self.drag = Some((start - rows * height, true));
            return true;
        }
        has_scrolled
    }

    fn press(&mut self, x: i32, y: i32) -> Option<Outcome> {
        self.is_armed = true;
        if let Some(depth) = self.panel_at(x, y) {
            let panel = &mut self.panels[depth];
            if let Some(direction) = panel.arrow_at(x, y) {
                let page = panel.shown_count().saturating_sub(1).max(1) as isize;
                if panel.scroll(direction * page) {
                    self.panels.truncate(depth + 1);
                }
            }
            self.drag = self.is_touch.then_some((y, false));
            return None;
        }
        match self.cell_at(x, y) {
            Some(index) if self.opened != Some(index) || self.panels.is_empty() => self.press_bar(index),
            _ => Some(Outcome::Cancelled),
        }
    }

    fn release(&mut self, x: i32, y: i32) -> Option<Outcome> {
        let has_scrolled = self.drag.take().is_some_and(|(_, has_scrolled)| has_scrolled);
        if !self.is_armed || has_scrolled {
            return None;
        }
        let panel = &self.panels[self.panel_at(x, y)?];
        let entry = &panel.entries[panel.item_at(x, y)?];
        entry
            .submenu
            .is_none()
            .then(|| Outcome::Chosen(entry.item.clone()))
    }

    /// 選んでいる項目を決める。
    fn accept(&mut self) -> Option<Outcome> {
        let panel = self.panels.last()?;
        let entry = &panel.entries[panel.selected?];
        if entry.submenu.is_none() {
            return Some(Outcome::Chosen(entry.item.clone()));
        }
        if self.open_child(self.panels.len() - 1) {
            self.select_first();
        }
        None
    }

    fn press_key(&mut self, key: u16) -> Option<Outcome> {
        match key {
            key::UP | key::DOWN | key::ENTER if self.panels.is_empty() => return self.open_selected(),
            key::UP | key::DOWN => {
                if let Some(panel) = self.panels.last_mut() {
                    panel.move_selection(key == key::DOWN);
                }
            }
            key::ENTER => return self.accept(),
            key::RIGHT => {
                let has_child = self.panels.last().is_some_and(|panel| {
                    panel
                        .selected
                        .is_some_and(|index| panel.entries[index].submenu.is_some())
                });
                if has_child {
                    return self.accept();
                }
                self.move_on_bar(true);
            }
            key::LEFT if self.panels.len() > 1 => drop(self.panels.pop()),
            key::LEFT => self.move_on_bar(false),
            key::ESCAPE if self.panels.len() > 1 => drop(self.panels.pop()),
            key::ESCAPE | key::F10 => return Some(Outcome::Cancelled),
            _ => {
                if let Some(panel) = self.panels.last_mut() {
                    panel.selected = Some(Entry::find(panel.entries, key)?);
                    return self.accept();
                }
                let index = Entry::find(self.entries, key)?;
                return self.press_bar(index);
            }
        }
        None
    }

    /// 終わったら、その結果を返す。
    pub fn receive(&mut self, input: Input) -> Option<Outcome> {
        match input {
            Input::MouseMove { x, y } => {
                if !self.drag(x, y) {
                    self.point(x, y);
                }
            }
            Input::MouseDown { x, y, .. } => return self.press(x, y),
            Input::MouseUp { x, y, .. } => return self.release(x, y),
            Input::MouseLeave => self.pointer = None,
            Input::Wheel { x, y, delta } => {
                if let Some(depth) = self.panel_at(x, y) {
                    let rows = -(delta / WHEEL_STEP) as isize;
                    if self.panels[depth].scroll(rows) {
                        self.panels.truncate(depth + 1);
                        self.panels[depth].selected = self.panels[depth].item_at(x, y);
                    }
                }
            }
            Input::KeyDown { key, .. } => return self.press_key(key),
            _ => {}
        }
        None
    }

    /// 項目の今の状態に合わせる。見た目が変わったら真を返す。
    pub fn refresh(&mut self) -> bool {
        let is_changed = self
            .entries
            .iter()
            .fold(false, |is_changed, entry| entry.refresh() | is_changed);
        // 選べなくなった項目は、選ぶのをやめて、その子を閉じる。
        let is_lost = |panel: &Panel| {
            panel
                .selected
                .is_some_and(|index| !panel.entries[index].can_choose())
        };
        if let Some(depth) = self.panels.iter().position(is_lost) {
            self.panels[depth].selected = None;
            self.panels.truncate(depth + 1);
        }
        is_changed
    }

    /// 送るための矢印に乗っている間、少しずつ送る。
    pub fn scroll_with_arrow(&mut self) -> bool {
        self.ticks += 1;
        let Some((x, y)) = self
            .pointer
            .filter(|_| self.ticks.is_multiple_of(SCROLL_INTERVAL) && !self.is_touch)
        else {
            return false;
        };
        let Some(depth) = self.panel_at(x, y) else {
            return false;
        };
        let is_scrolled = self.panels[depth]
            .arrow_at(x, y)
            .is_some_and(|direction| self.panels[depth].scroll(direction));
        if is_scrolled {
            self.panels.truncate(depth + 1);
        }
        is_scrolled
    }

    /// 画像の外に置くバーと、画像に重ねる部分。
    pub fn draw(&self) -> (Option<Bitmap>, Option<Bitmap>) {
        let bar = self
            .bar
            .as_ref()
            .map(|bar| (bar.area, bar.picture(self.entries, self.opened)));
        let is_inside = |area: &Rect| area.top >= 0;
        let bar_area = bar.as_ref().map(|(area, _)| *area).filter(is_inside);
        let areas = self.panels.iter().map(|panel| panel.area).chain(bar_area);
        let size = areas.fold((0, 0), |(right, bottom), area| {
            (area.right.max(right), area.bottom.max(bottom))
        });
        let mut overlay = Bitmap::new(size.0, size.1, 0);
        let bar = match bar {
            Some((area, picture)) if is_inside(&area) => {
                overlay.copy(0, area.top, &picture, picture.bounds());
                None
            }
            other => other.map(|(_, picture)| picture),
        };
        self.panels.iter().for_each(|panel| panel.draw(&mut overlay));
        (bar, (size.0 > 0 && size.1 > 0).then_some(overlay))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::MouseButton;

    fn entry(label: &str, number: i64, submenu: Option<Vec<Entry>>) -> Entry {
        let (label, mnemonic) = super::super::parse_caption(label);
        Entry {
            label,
            mnemonic,
            submenu,
            item: number.into(),
            ..super::super::tests::entry("")
        }
    }

    fn entries() -> Vec<Entry> {
        let deep = vec![entry("&X", 20, None), entry("Y", 21, None)];
        let file = vec![
            entry("Load", 10, None),
            entry("-", 0, None),
            entry("&More", 11, Some(deep)),
        ];
        let many = (0..100).map(|number| entry("item", 100 + number, None)).collect();
        vec![
            entry("&File", 1, Some(file)),
            entry("&Many", 2, Some(many)),
            entry("Run", 3, None),
        ]
    }

    fn tracker(entries: &[Entry]) -> Tracker<'_> {
        let look = Look::for_test();
        let bar = Bar::new(entries, 1280, &look);
        Tracker::new(entries, Some(bar), Rect::new(0, 0, 1280, 720), look, false)
    }

    fn number(outcome: Option<Outcome>) -> Option<i64> {
        match outcome? {
            Outcome::Chosen(item) => item.int().ok(),
            Outcome::Cancelled => Some(-1),
        }
    }

    fn center(area: Rect) -> (i32, i32) {
        ((area.left + area.right) / 2, (area.top + area.bottom) / 2)
    }

    #[test]
    fn chooses_with_keys() {
        let entries = entries();
        let mut tracker = tracker(&entries);
        let mut press = |key| number(tracker.receive(Input::KeyDown { key, repeat: false }));
        assert_eq!(press(b'F'.into()), None);
        assert_eq!(press(key::DOWN), None);
        // 区切り線は飛ばす。
        assert_eq!(press(key::DOWN), None);
        assert_eq!(press(key::RIGHT), None);
        assert_eq!(press(key::DOWN), None);
        assert_eq!(press(key::ENTER), Some(21));
        assert_eq!(press(key::ESCAPE), None);
        assert_eq!(press(key::ESCAPE), Some(-1));
    }

    #[test]
    fn draws_opaque_panels() {
        let entries = entries();
        let mut tracker = tracker(&entries);
        tracker.select_bar();
        tracker.press_key(key::DOWN);
        let (bar, overlay) = tracker.draw();
        let (overlay, area) = (overlay.unwrap(), tracker.panels[0].area);
        assert!(bar.is_some());
        assert_eq!((overlay.width(), overlay.height()), (area.right, area.bottom));
        for (y, row) in overlay.pixels().chunks(area.right as usize).enumerate() {
            for (x, color) in row.iter().enumerate() {
                let alpha = if area.contains(x as i32, y as i32) {
                    0xff
                } else {
                    0
                };
                assert_eq!(color >> 24, alpha, "{x}, {y}");
            }
        }
    }

    #[test]
    fn opens_the_bar_with_keys() {
        let entries = entries();
        let mut tracker = tracker(&entries);
        tracker.select_bar();
        let first = tracker.opened;
        assert!(first.is_some() && tracker.panels.is_empty());
        tracker.press_key(key::RIGHT);
        assert!(tracker.panels.is_empty());
        tracker.press_key(key::LEFT);
        assert_eq!(tracker.opened, first);
        tracker.press_key(key::DOWN);
        assert!(tracker.panels[0].selected.is_some());
    }

    #[test]
    fn chooses_with_mouse() {
        let entries = entries();
        let mut tracker = tracker(&entries);
        let button = MouseButton::Left;
        assert!(tracker.press_bar(0).is_none());
        // 開いたときに押したボタンを離す。
        let (x, y) = center(tracker.bar.as_ref().unwrap().cells[0]);
        assert_eq!(number(tracker.receive(Input::MouseUp { x, y, button })), None);
        let (x, y) = center(tracker.panels[0].row(2).unwrap());
        tracker.receive(Input::MouseMove { x, y });
        let (x, y) = center(tracker.panels[1].row(0).unwrap());
        tracker.receive(Input::MouseMove { x, y });
        assert_eq!(number(tracker.receive(Input::MouseUp { x, y, button })), Some(20));
        // 隣の項目に乗ると、そちらが開く。
        let (x, y) = center(tracker.bar.as_ref().unwrap().cells[1]);
        tracker.receive(Input::MouseMove { x, y });
        assert_eq!((tracker.opened, tracker.panels.len()), (Some(1), 1));
        assert_eq!(
            number(tracker.receive(Input::MouseDown {
                x: 1279,
                y: 719,
                button
            })),
            Some(-1)
        );
    }

    #[test]
    fn follows_the_items_while_open() {
        krkrz_tjs2::initialize();
        let item = krkrz_tjs2::evaluate(&"%[_enabled: 1, _checked: 0]".into(), "test", None).unwrap();
        let set = |name: &str, value: i64| item.object().unwrap().set(name, Value::from(value)).unwrap();
        let mut entries = entries();
        entries[0].submenu.as_mut().unwrap()[2].item = item.clone();
        let mut tracker = tracker(&entries);
        tracker.press_bar(0);
        tracker.panels[0].selected = Some(2);
        tracker.open_child(0);
        assert!(!tracker.refresh() && tracker.panels.len() == 2);
        set("_enabled", 0);
        assert!(tracker.refresh() && tracker.panels.len() == 1);
        assert_eq!(tracker.panels[0].selected, None);
        set("_checked", 1);
        assert!(tracker.refresh() && tracker.panels[0].entries[2].is_checked.get());
    }

    #[test]
    fn scrolls_a_long_menu() {
        let entries = entries();
        let mut tracker = tracker(&entries);
        tracker.press_bar(1);
        let panel = &mut tracker.panels[0];
        assert!(panel.area.height() <= 720 && panel.shown_count() < 100);
        panel.move_selection(false);
        assert!(panel.row(panel.selected.unwrap()).is_some());
        assert_eq!(panel.selected, Some(99));
        assert!(!panel.scroll(1) && panel.scroll(-3));
        panel.move_selection(true);
        assert!(panel.selected == Some(0) && panel.row(0).is_some());
    }

    #[test]
    fn scrolls_with_a_finger() {
        let entries = entries();
        let mut tracker = Tracker {
            is_touch: true,
            ..tracker(&entries)
        };
        let button = MouseButton::Left;
        tracker.press_bar(1);
        let (x, y) = center(tracker.panels[0].area);
        tracker.receive(Input::MouseDown { x, y, button });
        tracker.receive(Input::MouseMove { x, y: y - 100 });
        assert_eq!(
            number(tracker.receive(Input::MouseUp {
                x,
                y: y - 100,
                button
            })),
            None
        );
        assert!(tracker.panels[0].row(0).is_none());
        tracker.receive(Input::MouseDown { x, y, button });
        assert!(number(tracker.receive(Input::MouseUp { x, y, button })).unwrap() > 100);
    }

    #[test]
    fn stays_inside_the_screen() {
        let entries = entries();
        let look = Look::for_test();
        let limit = Rect::new(0, 0, 1280, 720);
        let mut tracker = Tracker::new(&entries, None, limit, look, false);
        tracker.open_popup((1279, 719));
        tracker.panels[0].selected = Some(0);
        tracker.open_child(0);
        assert!(
            tracker
                .panels
                .iter()
                .all(|panel| limit.contains_rect(&panel.area))
        );
        assert!(tracker.panels[1].area.right <= tracker.panels[0].area.left + 2);
    }
}
