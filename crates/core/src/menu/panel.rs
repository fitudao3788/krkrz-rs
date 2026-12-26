//! 縦に並ぶ、開いたメニュー。

use krkrz_graphics::{Bitmap, Rect};

use super::{
    Entry,
    look::{BORDER_COLOR, Look, PANEL_COLOR, SELECTED_COLOR},
};

const ROW_HEIGHT: i32 = 26;
const SEPARATOR_HEIGHT: i32 = 9;
const ARROW_HEIGHT: i32 = 18;
/// 名前の左の印と、右の矢印のための幅。
const MARGIN: i32 = 28;
const SHORTCUT_GAP: i32 = 24;

pub struct Panel<'a> {
    pub entries: &'a [Entry],
    pub area: Rect,
    pub selected: Option<usize>,
    look: Look,
    /// いちばん上に見えている項目。
    first: usize,
    /// 収まらないときに上下に付ける、送るための矢印の高さ。
    arrow_height: i32,
}

fn row_height(entry: &Entry, look: &Look) -> i32 {
    look.scaled(if entry.is_separator() {
        SEPARATOR_HEIGHT
    } else {
        ROW_HEIGHT
    })
}

impl<'a> Panel<'a> {
    /// `(x, y)` に開く。右に収まらなければ、右端を `other_right` に合わせる。
    pub fn new(
        entries: &'a [Entry],
        (x, y): (i32, i32),
        other_right: Option<i32>,
        limit: Rect,
        look: &Look,
    ) -> Self {
        let widest = |text: fn(&Entry) -> &str| {
            entries
                .iter()
                .map(|entry| look.width(text(entry)))
                .max()
                .unwrap_or(0)
        };
        let shortcut = widest(|entry| &entry.shortcut);
        let gap = if shortcut > 0 {
            look.scaled(SHORTCUT_GAP)
        } else {
            0
        };
        let width = widest(|entry| &entry.label) + gap + shortcut + look.scaled(MARGIN) * 2 + 2;
        let full = entries.iter().map(|entry| row_height(entry, look)).sum::<i32>() + 2;
        let height = full.min(limit.height());
        let left = match other_right {
            Some(right) if x + width > limit.right => right - width,
            _ => x.min(limit.right - width),
        };
        let top = y.min(limit.bottom - height).max(limit.top);
        Self {
            entries,
            area: Rect::new(left.max(limit.left), top, width, height),
            selected: None,
            look: look.clone(),
            first: 0,
            arrow_height: if full > height {
                look.scaled(ARROW_HEIGHT)
            } else {
                0
            },
        }
    }

    /// 項目が並ぶ部分。
    fn list(&self) -> Rect {
        let edge = self.arrow_height + 1;
        Rect::new(
            self.area.left + 1,
            self.area.top + edge,
            self.area.width() - 2,
            self.area.height() - edge * 2,
        )
    }

    fn rows(&self) -> impl Iterator<Item = (usize, Rect)> {
        let list = self.list();
        let mut top = list.top;
        let entries = self.entries.iter().enumerate().skip(self.first);
        entries.map_while(move |(index, entry)| {
            let row = Rect::new(list.left, top, list.width(), row_height(entry, &self.look));
            top = row.bottom;
            (row.bottom <= list.bottom).then_some((index, row))
        })
    }

    pub fn row(&self, index: usize) -> Option<Rect> {
        self.rows().find(|(shown, _)| *shown == index).map(|(_, row)| row)
    }

    pub fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        let (index, _) = self.rows().find(|(_, row)| row.contains(x, y))?;
        self.entries[index].can_choose().then_some(index)
    }

    /// 送るための矢印の上なら、その向き。
    pub fn arrow_at(&self, x: i32, y: i32) -> Option<isize> {
        let list = self.list();
        (self.arrow_height > 0 && self.area.contains(x, y) && !list.contains(x, y))
            .then_some(if y < list.top { -1 } else { 1 })
    }

    fn can_scroll(&self, direction: isize) -> bool {
        let last = self.rows().last().map_or(0, |(index, _)| index);
        if direction < 0 {
            self.first > 0
        } else {
            last + 1 < self.entries.len()
        }
    }

    /// 送れたら真を返す。
    pub fn scroll(&mut self, rows: isize) -> bool {
        let before = self.first;
        for _ in 0..rows.unsigned_abs() {
            if self.can_scroll(rows) {
                self.first = self.first.saturating_add_signed(rows.signum());
            }
        }
        self.first != before
    }

    pub fn shown_count(&self) -> usize {
        self.rows().count()
    }

    pub fn row_height(&self) -> i32 {
        self.look.scaled(ROW_HEIGHT)
    }

    pub fn move_selection(&mut self, is_down: bool) {
        let count = self.entries.len();
        if count == 0 {
            return;
        }
        let start = self.selected.unwrap_or(if is_down { count - 1 } else { 0 });
        let step = |distance: usize| (start + if is_down { distance } else { count * 2 - distance }) % count;
        self.selected = (1..=count)
            .map(step)
            .find(|&index| self.entries[index].can_choose());
        let Some(selected) = self.selected else { return };
        self.first = self.first.min(selected);
        while self.row(selected).is_none() && self.scroll(1) {}
    }

    pub fn draw(&self, screen: &mut Bitmap) {
        let bounds = screen.bounds();
        screen.fill(self.area.intersect(&bounds), BORDER_COLOR);
        let inside = Rect::new(
            self.area.left + 1,
            self.area.top + 1,
            self.area.width() - 2,
            self.area.height() - 2,
        );
        screen.fill(inside.intersect(&bounds), PANEL_COLOR);
        let margin = self.look.scaled(MARGIN);
        for (index, row) in self.rows() {
            let entry = &self.entries[index];
            if entry.is_separator() {
                let line = Rect::new(row.left, (row.top + row.bottom) / 2, row.width(), 1);
                screen.fill(line.intersect(&bounds), BORDER_COLOR);
                continue;
            }
            if self.selected == Some(index) {
                screen.fill(row.intersect(&bounds), SELECTED_COLOR);
            }
            self.look.write_label(screen, row, row.left + margin, entry);
            let mut write =
                |text: &str, left: i32| self.look.write(screen, row, left, text, entry.is_enabled.get());
            write(
                &entry.shortcut,
                row.right - margin - self.look.width(&entry.shortcut),
            );
            if entry.is_checked.get() {
                write("✓", row.left + margin / 4);
            }
            if entry.submenu.is_some() {
                write("›", row.right - margin / 2);
            }
            if let Some(icon) = entry.icon {
                let place = Rect::new(row.left, row.top, margin, row.height());
                self.look.draw_icon(screen, place, icon, entry.is_enabled.get());
            }
        }
        if self.arrow_height > 0 {
            let list = self.list();
            let tops = [(list.top - self.arrow_height, "▲", -1), (list.bottom, "▼", 1)];
            for (top, text, direction) in tops {
                let row = Rect::new(list.left, top, list.width(), self.arrow_height);
                let left = (row.left + row.right - self.look.width(text)) / 2;
                self.look
                    .write(screen, row, left, text, self.can_scroll(direction));
            }
        }
    }
}
