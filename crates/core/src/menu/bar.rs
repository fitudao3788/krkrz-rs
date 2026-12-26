//! 横に並ぶメニューバー。

use krkrz_graphics::{Bitmap, Rect};

use super::{
    Entry,
    look::{BORDER_COLOR, Look, PANEL_COLOR, SELECTED_COLOR},
};

const HEIGHT: i32 = 26;
const PADDING: i32 = 10;
/// 1 文字か絵だけの項目の幅。文字が変わっても、隣の項目が動かないようにする。
const BUTTON_WIDTH: i32 = 34;

fn cell_width(entry: &Entry, look: &Look) -> i32 {
    let is_button = entry.icon.is_some() || entry.submenu.is_none() && entry.label.chars().count() == 1;
    if is_button {
        look.scaled(BUTTON_WIDTH)
    } else {
        look.width(&entry.label) + look.scaled(PADDING) * 2
    }
}

pub struct Bar {
    /// ゲームの画像の左上から、画面の画素で測った場所。画像の外にあるバーは、`top` が負になる。
    pub area: Rect,
    pub cells: Vec<Rect>,
    look: Look,
}

impl Bar {
    /// ゲームの画像のすぐ上に置くバー。収まらなければ、文字を小さくする。
    pub fn new(entries: &[Entry], width: i32, look: &Look) -> Self {
        let mut look = look.clone();
        let widths =
            |look: &Look| -> Vec<i32> { entries.iter().map(|entry| cell_width(entry, look)).collect() };
        let mut cells = widths(&look);
        while cells.iter().sum::<i32>() > width && look.scaled(HEIGHT) > HEIGHT / 2 {
            look = look.smaller();
            cells = widths(&look);
        }
        let height = look.scaled(HEIGHT);
        let is_right = |index: usize| entries[..=index].iter().any(|entry| entry.is_right);
        let rest: i32 = width - cells.iter().sum::<i32>();
        let mut left = 0;
        let place = |(index, cell_width): (usize, &i32)| {
            let shift = if is_right(index) { rest.max(0) } else { 0 };
            let cell = Rect::new(left + shift, -height, *cell_width, height);
            left += cell_width;
            cell
        };
        Self {
            area: Rect::new(0, -height, width, height),
            cells: cells.iter().enumerate().map(place).collect(),
            look,
        }
    }

    /// ゲームの画像の上端に重ねたもの。
    pub fn inside(mut self) -> Self {
        let height = self.area.height();
        self.area = self.area.offset(0, height);
        self.cells
            .iter_mut()
            .for_each(|cell| *cell = cell.offset(0, height));
        self
    }

    pub fn cell_at(&self, x: i32, y: i32) -> Option<usize> {
        self.cells.iter().position(|cell| cell.contains(x, y))
    }

    /// バーだけの画像。
    pub fn picture(&self, entries: &[Entry], selected: Option<usize>) -> Bitmap {
        let mut picture = Bitmap::new(self.area.width(), self.area.height(), PANEL_COLOR);
        for (index, (entry, cell)) in entries.iter().zip(&self.cells).enumerate() {
            let cell = cell.offset(0, -self.area.top);
            if selected == Some(index) && entry.can_choose() {
                picture.fill(cell.intersect(&picture.bounds()), SELECTED_COLOR);
            }
            if let Some(icon) = entry.icon {
                self.look
                    .draw_icon(&mut picture, cell, icon, entry.is_enabled.get());
            } else {
                let left = cell.left + (cell.width() - self.look.width(&entry.label)) / 2;
                self.look.write_label(&mut picture, cell, left, entry);
            }
        }
        let line = Rect::new(0, self.area.height() - 1, self.area.width(), 1);
        picture.fill(line, BORDER_COLOR);
        picture
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::entry, *};
    use crate::menu::icon::Icon;

    #[test]
    fn keeps_places_when_a_button_changes() {
        let left_of = |button: &str| {
            let entries = [entry("File"), entry("1.0"), entry(button)];
            Bar::new(&entries, 400, &Look::for_test()).cells[2].left
        };
        assert_eq!(left_of("+"), left_of("x"));
    }

    #[test]
    fn draws_icons() {
        let mut close = entry("");
        close.icon = Some(Icon::Close);
        let entries = [close];
        let picture = Bar::new(&entries, 100, &Look::for_test()).picture(&entries, None);
        let dark = picture
            .pixels()
            .iter()
            .filter(|color| **color & 0xff < 0x60)
            .count();
        assert!(dark > 5, "{dark}");
    }
}
