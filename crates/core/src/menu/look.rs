//! メニューの大きさと色、文字の描き方。

use std::rc::Rc;

use krkrz_graphics::{Bitmap, Rect};

use super::{Entry, icon::Icon};
use crate::{
    font::Font,
    platform::Display,
    text_box::{centered_top, draw_text, label_font},
};

/// タッチ画面のメニューは、この高さの画面を基準に大きさを決める。
const BASE_HEIGHT: i32 = 720;
const FONT_HEIGHT: i32 = 16;
/// 文字の基準線から下線までの距離。
const UNDERLINE_GAP: i32 = 2;
/// 指で押しやすいように、タッチ画面では大きくする。
const TOUCH_SCALE: f32 = 1.7;

pub const PANEL_COLOR: u32 = 0xfff2_f2f2;
pub const BORDER_COLOR: u32 = 0xffa0_a0a0;
pub const SELECTED_COLOR: u32 = 0xff99_c9ef;
const TEXT_COLOR: u32 = 0xff10_1010;
const DISABLED_COLOR: u32 = 0xff9a_9a9a;

#[derive(Clone)]
pub struct Look {
    scale: f32,
    font: Rc<Font>,
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

impl Look {
    fn new(scale: f32) -> Self {
        let font = label_font((FONT_HEIGHT as f32 * scale).round() as i32);
        Self { scale, font }
    }

    /// `height` は、ゲームの画像の高さ。
    pub fn for_display(display: Display, height: i32, is_touch: bool) -> Self {
        if !is_touch {
            return Self::new(display.density as f32);
        }
        let height = height.max(BASE_HEIGHT) as f32 * display.scale as f32;
        Self::new(height / BASE_HEIGHT as f32 * TOUCH_SCALE)
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn smaller(&self) -> Self {
        Self::new(self.scale * 0.9)
    }

    #[cfg(test)]
    pub fn for_test() -> Self {
        let font = crate::font::Fonts::default().open(&crate::font::FontSpec::default());
        Self { scale: 1.0, font }
    }

    pub fn scaled(&self, length: i32) -> i32 {
        (length as f32 * self.scale).round() as i32
    }

    pub fn width(&self, text: &str) -> i32 {
        self.font.text_size(&units(text)).0
    }

    /// `row` の中央の高さに、`left` から書く。
    pub fn write(&self, target: &mut Bitmap, row: Rect, left: i32, text: &str, is_enabled: bool) {
        let text = units(text);
        let top = centered_top(&self.font, row);
        let color = if is_enabled { TEXT_COLOR } else { DISABLED_COLOR };
        let clip = row.intersect(&target.bounds());
        draw_text(target, &self.font, clip, (left, top), &text, color);
    }

    /// `row` の中央に描く。
    pub fn draw_icon(&self, target: &mut Bitmap, row: Rect, icon: Icon, is_enabled: bool) {
        let color = if is_enabled { TEXT_COLOR } else { DISABLED_COLOR };
        icon.draw(target, row, self.scale, color);
    }

    /// 項目の名前を書き、キーで選べる文字に下線を引く。
    pub fn write_label(&self, target: &mut Bitmap, row: Rect, left: i32, entry: &Entry) {
        self.write(target, row, left, &entry.label, entry.is_enabled.get());
        let Some((_, position)) = entry.mnemonic else {
            return;
        };
        let text = units(&entry.label);
        let width_until = |end: usize| self.font.text_size(&text[..end]).0;
        let (start, end) = (width_until(position), width_until(position + 1));
        let baseline = centered_top(&self.font, row) + self.font.ascent();
        let top = baseline + self.scaled(UNDERLINE_GAP);
        let line = Rect::new(left + start, top, end - start, self.scaled(1).max(1));
        let color = if entry.is_enabled.get() {
            TEXT_COLOR
        } else {
            DISABLED_COLOR
        };
        target.fill(line.intersect(&row).intersect(&target.bounds()), color);
    }
}
