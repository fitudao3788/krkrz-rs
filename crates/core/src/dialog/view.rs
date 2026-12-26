//! ダイアログの部品の配置と描き方。

use std::rc::Rc;

use krkrz_graphics::{Bitmap, Rect};

use super::{
    Dialog,
    control::{Align, Control, Kind},
};
use crate::{
    engine::engine,
    font::{Font, FontSpec},
    text_box::{centered_top, draw_text},
};

/// 9 ポイントの文字での、ダイアログ用の単位の画素数。
const UNIT: f32 = 1.5;
const BASE_POINT: f32 = 9.0;
/// 元の大きさでは読みにくいので、少し大きくする。
const ENLARGING: f32 = 1.25;
/// 画面の縁との間を、これだけ空ける。
const FILLED: f32 = 0.96;

/// 以下の長さは、ダイアログ用の単位で表す。
const TITLE_HEIGHT: i32 = 15;
const FONT_HEIGHT: i32 = 8;
const ROW_HEIGHT: i32 = 10;
/// `y` などの下端は、文字の高さちょうどの欄からはみ出す。
const DESCENT: i32 = 2;
const CHOICE_HEIGHT: i32 = 13;
const MARK_SIZE: i32 = 8;
const KNOB_WIDTH: i32 = 6;
const BAR_WIDTH: i32 = 8;
const PADDING: i32 = 2;
/// ドロップダウンに一度に出す項目の数。
const SHOWN_CHOICES: usize = 12;

const PANEL_COLOR: u32 = 0xfff2_f2f2;
const TITLE_COLOR: u32 = 0xffdd_e4ee;
const BORDER_COLOR: u32 = 0xffa0_a0a0;
const FIELD_COLOR: u32 = 0xffff_ffff;
const BUTTON_COLOR: u32 = 0xffe2_e2e2;
const POINTED_COLOR: u32 = 0xffcc_e4f7;
const SELECTED_COLOR: u32 = 0xff99_c9ef;
const ACCENT_COLOR: u32 = 0xff20_78c8;
const TEXT_COLOR: u32 = 0xff10_1010;
const DISABLED_COLOR: u32 = 0xff9a_9a9a;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// 画面の画素で表した、ダイアログ全体の配置。
pub struct View {
    unit: f32,
    pub panel: Rect,
    font: Rc<Font>,
    limit: Rect,
    /// ずらしていないときの左上。
    center: (i32, i32),
}

impl View {
    /// `scale` は、文字の大きさの倍率。画面に入らないときは、入るまで縮める。
    pub fn new(
        dialog: &Dialog,
        (width, height): (i32, i32),
        scale: f32,
        open_font: impl Fn(i32) -> Rc<Font>,
    ) -> Self {
        let point = UNIT * dialog.point_size as f32 / BASE_POINT;
        let (columns, rows) = (dialog.size.0.max(1), dialog.size.1.max(1) + TITLE_HEIGHT);
        let limit = (width as f32 / columns as f32).min(height as f32 / rows as f32) * FILLED;
        let unit = (point * scale * ENLARGING).min(limit);
        let scaled = |length: i32| (length as f32 * unit).round() as i32;
        let size = (scaled(columns), scaled(rows));
        let center = ((width - size.0) / 2, (height - size.1) / 2);
        let inside = |position: i32, length: i32, limit: i32| position.min(limit - length).max(0);
        let left = inside(center.0 + dialog.offset.0, size.0, width);
        let top = inside(center.1 + dialog.offset.1, size.1, height);
        Self {
            unit,
            panel: Rect::new(left, top, size.0, size.1),
            font: open_font(scaled(FONT_HEIGHT).max(1)),
            limit: Rect::new(0, 0, width, height),
            center,
        }
    }

    /// 左上を `position` に置くための、中央からのずれ。
    pub fn offset_for(&self, (left, top): (i32, i32)) -> (i32, i32) {
        (left - self.center.0, top - self.center.1)
    }

    fn scaled(&self, length: i32) -> i32 {
        (length as f32 * self.unit).round() as i32
    }

    pub fn title(&self) -> Rect {
        Rect::new(
            self.panel.left,
            self.panel.top,
            self.panel.width(),
            self.scaled(TITLE_HEIGHT),
        )
    }

    pub fn close_button(&self) -> Rect {
        let title = self.title();
        let width = title.height() * 3 / 2;
        Rect::new(title.right - width, title.top, width, title.height())
    }

    /// 部品の範囲。ドロップダウンの高さは、開いたときの分を含まない。
    pub fn area(&self, control: &Control) -> Rect {
        let area = control.area;
        let height = match control.kind {
            Kind::Choice => CHOICE_HEIGHT,
            _ => area.height(),
        };
        let edge = |origin: i32, length: i32| origin + self.scaled(length);
        let (left, top) = (self.panel.left, self.title().bottom);
        let place = (edge(left, area.left), edge(top, area.top));
        Rect::new(
            place.0,
            place.1,
            edge(left, area.right) - place.0,
            edge(top, area.top + height) - place.1,
        )
    }

    pub fn row_height(&self) -> i32 {
        self.scaled(ROW_HEIGHT).max(1)
    }

    /// 一覧で一度に見える行の数。
    pub fn shown_rows(&self, control: &Control) -> usize {
        ((self.area(control).height() - 2) / self.row_height()).max(1) as usize
    }

    /// 一覧の右端の、送るための帯。
    pub fn scroll_bar(&self, area: Rect) -> Rect {
        let width = self.scaled(BAR_WIDTH);
        Rect::new(area.right - width, area.top, width, area.height())
    }

    /// 開いたドロップダウンの範囲と、見える行の数。下に入らなければ上に開く。
    pub fn choice_list(&self, control: &Control) -> (Rect, usize) {
        let area = self.area(control);
        let below = self.limit.bottom - area.bottom;
        let is_below = below >= area.top || below >= self.row_height() * control.items.len() as i32 + 2;
        let room = if is_below { below } else { area.top };
        let rows = ((room - 2) / self.row_height()).max(1) as usize;
        let rows = rows.min(control.items.len()).clamp(1, SHOWN_CHOICES);
        let height = self.row_height() * rows as i32 + 2;
        let top = if is_below { area.bottom } else { area.top - height };
        (Rect::new(area.left, top, area.width(), height), rows)
    }

    /// つまみを動かせる範囲の、左端と幅。
    fn track(&self, area: Rect) -> (i32, i32) {
        let half = self.scaled(KNOB_WIDTH) / 2 + self.scaled(PADDING);
        (area.left + half, (area.width() - half * 2).max(1))
    }

    /// 横の位置に当たる、つまみの値。
    pub fn slider_value(&self, control: &Control, x: i32) -> i64 {
        let (left, width) = self.track(self.area(control));
        let (first, last) = control.range;
        let ratio = f64::from(x - left) / f64::from(width);
        first + ((last - first) as f64 * ratio.clamp(0.0, 1.0)).round() as i64
    }

    /// 改行と幅で分けた行。
    pub fn wrap(&self, text: &str, width: i32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.replace("\r\n", "\n").split(['\n', '\r']) {
            let (mut line, mut used) = (String::new(), 0);
            for character in paragraph.chars() {
                let advance = self.font.text_size(character.encode_utf16(&mut [0; 2])).0;
                if used + advance > width && !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                    used = 0;
                }
                line.push(character);
                used += advance;
            }
            lines.push(line);
        }
        lines
    }

    /// 読むだけの欄の、折り返した行。
    pub fn field_lines(&self, control: &Control) -> Vec<String> {
        let area = self.area(control);
        self.wrap(&control.text, area.width() - self.scaled(BAR_WIDTH + PADDING * 2))
    }

    fn write_with(
        &self,
        target: &mut Bitmap,
        font: &Font,
        area: Rect,
        align: Align,
        text: &str,
        is_enabled: bool,
    ) {
        let text = units(text);
        let width = font.text_size(&text).0;
        let left = match align {
            Align::Left => area.left,
            Align::Center => area.left + (area.width() - width) / 2,
            Align::Right => area.right - width,
        };
        let top = centered_top(font, area);
        let color = if is_enabled { TEXT_COLOR } else { DISABLED_COLOR };
        let height = area.height() + self.scaled(DESCENT);
        let clip = Rect::new(area.left, area.top, area.width(), height).intersect(&target.bounds());
        draw_text(target, font, clip, (left, top), &text, color);
    }

    fn write(&self, target: &mut Bitmap, area: Rect, align: Align, text: &str, is_enabled: bool) {
        self.write_with(target, &self.font, area, align, text, is_enabled);
    }

    fn fill(&self, target: &mut Bitmap, area: Rect, color: u32) {
        target.fill(area.intersect(&target.bounds()), color);
    }

    fn frame(&self, target: &mut Bitmap, area: Rect, inside: u32, border: u32) {
        self.fill(target, area, border);
        self.fill(target, self.shrunk(area, 1), inside);
    }

    fn shrunk(&self, area: Rect, length: i32) -> Rect {
        let size = (area.width() - length * 2, area.height() - length * 2);
        Rect::new(
            area.left + length,
            area.top + length,
            size.0.max(0),
            size.1.max(0),
        )
    }

    fn padded(&self, area: Rect) -> Rect {
        let padding = self.scaled(PADDING);
        Rect::new(
            area.left + padding,
            area.top,
            (area.width() - padding * 2).max(0),
            area.height(),
        )
    }

    /// 三角の印。
    fn draw_arrow(&self, target: &mut Bitmap, area: Rect, color: u32) {
        let height = self.scaled(3).max(2);
        let (center, top) = (
            (area.left + area.right) / 2,
            (area.top + area.bottom - height) / 2,
        );
        for row in 0..height {
            let half = height - row;
            self.fill(target, Rect::new(center - half, top + row, half * 2, 1), color);
        }
    }

    /// 行を並べ、入りきらなければ右端に帯を描く。
    fn draw_rows(
        &self,
        target: &mut Bitmap,
        area: Rect,
        (top, shown, count): (usize, usize, usize),
        mut row: impl FnMut(usize) -> (String, bool),
        is_enabled: bool,
    ) {
        let inside = self.shrunk(area, 1);
        for index in top..count.min(top + shown) {
            let (text, is_selected) = row(index);
            let place = Rect::new(
                inside.left,
                inside.top + (index - top) as i32 * self.row_height(),
                inside.width(),
                self.row_height(),
            );
            if is_selected {
                self.fill(target, place, SELECTED_COLOR);
            }
            self.write(target, self.padded(place), Align::Left, &text, is_enabled);
        }
        if count > shown {
            let bar = self.shrunk(self.scroll_bar(area), 1);
            self.fill(target, bar, BUTTON_COLOR);
            let length = |rows: usize| (i64::from(bar.height()) * rows as i64 / count as i64) as i32;
            let knob = Rect::new(
                bar.left,
                bar.top + length(top),
                bar.width(),
                length(shown).max(self.scaled(4)),
            );
            self.fill(target, knob.intersect(&bar), BORDER_COLOR);
        }
    }

    fn draw_mark(&self, target: &mut Bitmap, control: &Control, area: Rect, is_round: bool) {
        let size = self.scaled(MARK_SIZE);
        let place = Rect::new(area.left, area.top + (area.height() - size) / 2, size, size);
        let color = if control.is_enabled {
            ACCENT_COLOR
        } else {
            DISABLED_COLOR
        };
        if is_round {
            self.fill_circle(target, place, BORDER_COLOR);
            self.fill_circle(target, self.shrunk(place, 1), FIELD_COLOR);
            if control.is_checked {
                self.fill_circle(target, self.shrunk(place, size / 4), color);
            }
        } else {
            self.frame(target, place, FIELD_COLOR, BORDER_COLOR);
            if control.is_checked {
                self.fill(target, self.shrunk(place, size / 4), color);
            }
        }
        let text = Rect::new(
            place.right + self.scaled(PADDING + 1),
            area.top,
            (area.right - place.right).max(0),
            area.height(),
        );
        self.write(target, text, Align::Left, &control.text, control.is_enabled);
    }

    fn fill_circle(&self, target: &mut Bitmap, area: Rect, color: u32) {
        let radius = area.width() as f32 / 2.0;
        for row in 0..area.height() {
            let distance = row as f32 + 0.5 - radius;
            let half = (radius * radius - distance * distance).max(0.0).sqrt();
            let (left, right) = ((radius - half).round() as i32, (radius + half).round() as i32);
            let line = Rect::new(area.left + left, area.top + row, right - left, 1);
            self.fill(target, line, color);
        }
    }

    fn draw_slider(&self, target: &mut Bitmap, control: &Control, area: Rect) {
        let (left, width) = self.track(area);
        let middle = (area.top + area.bottom) / 2;
        let thickness = self.scaled(2).max(2);
        let groove = Rect::new(left, middle - thickness / 2, width, thickness);
        self.frame(target, groove, BUTTON_COLOR, BORDER_COLOR);
        let (first, last) = control.range;
        let span = (last - first).max(1);
        let x_of = |value: i64| left + (i64::from(width) * (value - first) / span) as i32;
        // 目盛りが詰まりすぎるときは描かない。
        if span / control.interval < i64::from(width / 3) {
            for value in (first..=last).step_by(control.interval as usize) {
                let tick = Rect::new(x_of(value), middle + self.scaled(5), 1, self.scaled(2).max(1));
                self.fill(target, tick, BORDER_COLOR);
            }
        }
        let knob = Rect::new(
            x_of(control.position) - self.scaled(KNOB_WIDTH) / 2,
            middle - self.scaled(5),
            self.scaled(KNOB_WIDTH),
            self.scaled(10),
        );
        let color = if control.is_enabled {
            ACCENT_COLOR
        } else {
            DISABLED_COLOR
        };
        self.fill(target, knob, color);
    }

    fn draw_progress(&self, target: &mut Bitmap, control: &Control, area: Rect) {
        self.frame(target, area, FIELD_COLOR, BORDER_COLOR);
        let inside = self.shrunk(area, 1);
        let (first, last) = control.range;
        let part = |value: i64| (i64::from(inside.width()) * (value - first) / (last - first).max(1)) as i32;
        let filled = if control.is_endless {
            let length = inside.width() / 4;
            let left = part(control.position) * 5 / 4 - length;
            Rect::new(inside.left + left, inside.top, length, inside.height()).intersect(&inside)
        } else {
            Rect::new(inside.left, inside.top, part(control.position), inside.height())
        };
        self.fill(target, filled, ACCENT_COLOR);
    }

    fn draw_label(&self, target: &mut Bitmap, control: &Control, area: Rect) {
        let Kind::Label {
            align,
            is_centered,
            is_sunken,
        } = control.kind
        else {
            return;
        };
        if is_sunken {
            self.frame(target, area, PANEL_COLOR, BORDER_COLOR);
        }
        if let Some(face) = &control.face {
            let font = engine().fonts.open(&FontSpec {
                face: face.as_str().into(),
                height: area.height() * 2 / 3,
                ..Default::default()
            });
            let inside = self.padded(area);
            return self.write_with(target, &font, inside, align, &control.text, control.is_enabled);
        }
        if is_centered {
            let inside = if is_sunken { self.padded(area) } else { area };
            return self.write(target, inside, align, &control.text, control.is_enabled);
        }
        let height = self.scaled(FONT_HEIGHT);
        for (index, line) in self.wrap(&control.text, area.width()).iter().enumerate() {
            let row = Rect::new(area.left, area.top + index as i32 * height, area.width(), height);
            self.write(target, row, align, line, control.is_enabled);
        }
    }

    fn draw_control(&self, target: &mut Bitmap, dialog: &Dialog, index: usize) {
        let control = &dialog.controls[index];
        let area = self.area(control);
        let is_enabled = control.is_enabled;
        let is_focused = dialog.focus == Some(index) && is_enabled;
        let border = if is_focused { ACCENT_COLOR } else { BORDER_COLOR };
        let is_pointed = is_enabled && dialog.pointer.is_some_and(|(x, y)| area.contains(x, y));
        match control.kind {
            Kind::Group => {
                let top = area.top + self.scaled(FONT_HEIGHT) / 2;
                let frame = Rect::new(area.left, top, area.width(), area.bottom - top);
                self.frame(target, frame, PANEL_COLOR, BORDER_COLOR);
                if !control.text.is_empty() {
                    let left = area.left + self.scaled(5);
                    let width = self.font.text_size(&units(&control.text)).0 + self.scaled(PADDING * 2);
                    let label = Rect::new(left, area.top, width, self.scaled(FONT_HEIGHT));
                    self.fill(target, label, PANEL_COLOR);
                    self.write(target, label, Align::Center, &control.text, is_enabled);
                }
            }
            Kind::Label { .. } => self.draw_label(target, control, area),
            Kind::Button { .. } => {
                let color = if dialog.pressed == Some(index) {
                    SELECTED_COLOR
                } else if is_pointed {
                    POINTED_COLOR
                } else {
                    BUTTON_COLOR
                };
                self.frame(target, area, color, border);
                self.write(target, area, Align::Center, &control.text, is_enabled);
            }
            Kind::Check { .. } | Kind::Radio { .. } => {
                if is_pointed || is_focused {
                    self.fill(target, area, POINTED_COLOR);
                }
                self.draw_mark(target, control, area, matches!(control.kind, Kind::Radio { .. }));
            }
            Kind::Field {
                is_read_only,
                is_multiline,
            } => {
                let color = if is_read_only { PANEL_COLOR } else { FIELD_COLOR };
                self.frame(target, area, color, border);
                if is_multiline {
                    let lines = self.field_lines(control);
                    let rows = (control.top, self.shown_rows(control), lines.len());
                    self.draw_rows(target, area, rows, |row| (lines[row].clone(), false), is_enabled);
                } else {
                    self.write(target, self.padded(area), Align::Left, &control.text, is_enabled);
                }
            }
            Kind::List { .. } => {
                self.frame(target, area, FIELD_COLOR, border);
                let rows = (control.top, self.shown_rows(control), control.items.len());
                let row = |row: usize| (control.items[row].clone(), control.is_selected(row));
                self.draw_rows(target, area, rows, row, is_enabled);
            }
            Kind::Choice => {
                self.frame(
                    target,
                    area,
                    if is_enabled { FIELD_COLOR } else { PANEL_COLOR },
                    border,
                );
                let text = control.current.and_then(|current| control.items.get(current));
                let arrow = self.scroll_bar(area);
                let inside = self.padded(Rect::new(
                    area.left,
                    area.top,
                    arrow.left - area.left,
                    area.height(),
                ));
                self.write(
                    target,
                    inside,
                    Align::Left,
                    text.map_or("", String::as_str),
                    is_enabled,
                );
                let color = if is_enabled { TEXT_COLOR } else { DISABLED_COLOR };
                self.draw_arrow(target, arrow, color);
            }
            Kind::Slider => {
                if is_focused {
                    self.frame(target, area, PANEL_COLOR, SELECTED_COLOR);
                }
                self.draw_slider(target, control, area);
            }
            Kind::Progress => self.draw_progress(target, control, area),
            Kind::Unknown => {}
        }
    }

    /// ゲームの画面に重ねる画像。ダイアログの外は透明にする。
    pub fn draw(&self, dialog: &Dialog) -> Bitmap {
        let opened = dialog.opened.as_ref().map(|opened| {
            let control = &dialog.controls[opened.index];
            (opened, control, self.choice_list(control))
        });
        let mut size = (self.panel.right, self.panel.bottom);
        if let Some((_, _, (area, _))) = &opened {
            size = (size.0.max(area.right), size.1.max(area.bottom));
        }
        let mut target = Bitmap::new(size.0, size.1, 0);
        self.frame(&mut target, self.panel, PANEL_COLOR, BORDER_COLOR);
        let title = self.shrunk(self.title(), 1);
        self.fill(&mut target, title, TITLE_COLOR);
        let caption = Rect::new(
            title.left + self.scaled(5),
            title.top,
            title.width(),
            title.height(),
        );
        self.write(&mut target, caption, Align::Left, &dialog.title, true);
        let close = self.close_button();
        if dialog.pointer.is_some_and(|(x, y)| close.contains(x, y)) {
            self.fill(&mut target, self.shrunk(close, 1), SELECTED_COLOR);
        }
        self.write(&mut target, close, Align::Center, "×", true);
        for (index, control) in dialog.controls.iter().enumerate() {
            if control.is_visible {
                self.draw_control(&mut target, dialog, index);
            }
        }
        if let Some((opened, control, (area, shown))) = opened {
            self.frame(&mut target, area, FIELD_COLOR, ACCENT_COLOR);
            let rows = (opened.top, shown, control.items.len());
            let row = |row: usize| (control.items[row].clone(), opened.pointed == Some(row));
            self.draw_rows(&mut target, area, rows, row, true);
        }
        target
    }
}
