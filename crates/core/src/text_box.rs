//! 文字を入力してもらうための枠。

use krkrz_graphics::{Bitmap, Rect, color_map::Surface};

use crate::{
    engine::engine,
    font::{Font, FontSpec, TextStyle},
    native::window::Front,
    platform::{CursorShape, Input, MouseButton, WindowChange},
};

const FACES: &str = "Yu Gothic UI,Meiryo,Hiragino Sans,Noto Sans CJK JP,Noto Sans JP";
/// 大きさを決めるときの、基準の画面の高さ。
const BASE_HEIGHT: i32 = 720;

const PANEL_COLOR: u32 = 0xff20_2020;
const FIELD_COLOR: u32 = 0xfff4_f4f4;
const SELECTION_COLOR: u32 = 0xffa8_c8f0;
const CARET_COLOR: u32 = 0xff20_2020;
const BUTTON_COLOR: u32 = 0xff48_4848;
const LIGHT_TEXT: u32 = 0xffff_ffff;
const DARK_TEXT: u32 = 0xff10_1010;

mod key {
    pub const BACKSPACE: u16 = 0x08;
    pub const ENTER: u16 = 0x0d;
    pub const CONTROL: u16 = 0x11;
    pub const ESCAPE: u16 = 0x1b;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const DELETE: u16 = 0x2e;
    pub const A: u16 = 0x41;
    pub const C: u16 = 0x43;
    pub const V: u16 = 0x56;
    pub const X: u16 = 0x58;
}

pub struct Request<'a> {
    pub caption: &'a str,
    pub prompt: &'a str,
    pub initial: &'a str,
    pub is_multiline: bool,
}

/// 入力中の文字。
struct Editor {
    text: Vec<char>,
    caret: usize,
    /// 全体を選んでいる。次に入力した文字で置き換わる。
    is_selected: bool,
    /// 変換が終わっていない文字。
    composing: Vec<char>,
    is_multiline: bool,
}

impl Editor {
    fn new(initial: &str, is_multiline: bool) -> Self {
        let mut editor = Self {
            text: Vec::new(),
            caret: 0,
            is_selected: false,
            composing: Vec::new(),
            is_multiline,
        };
        editor.insert(initial);
        editor.is_selected = !editor.text.is_empty();
        editor
    }

    fn erase_selection(&mut self) -> bool {
        let is_erased = std::mem::take(&mut self.is_selected);
        if is_erased {
            self.text.clear();
            self.caret = 0;
        }
        is_erased
    }

    fn insert(&mut self, text: &str) {
        let is_accepted =
            |character: &char| !character.is_control() || (*character == '\n' && self.is_multiline);
        let added: Vec<char> = text.chars().filter(is_accepted).collect();
        if !added.is_empty() {
            self.erase_selection();
            let end = self.caret + added.len();
            self.text.splice(self.caret..self.caret, added);
            self.caret = end;
        }
    }

    /// 変換中の文字を替える。選んでいた文字は、変換を始めたときに消える。
    fn compose(&mut self, text: &str) {
        if !text.is_empty() {
            self.erase_selection();
        }
        self.composing = text.chars().collect();
    }

    /// 行ごとの、先頭と末尾の位置。
    fn lines(&self) -> Vec<(usize, usize)> {
        let breaks = self
            .text
            .iter()
            .enumerate()
            .filter(|(_, character)| **character == '\n')
            .map(|(index, _)| index);
        let mut start = 0;
        breaks
            .chain([self.text.len()])
            .map(|end| (std::mem::replace(&mut start, end + 1), end))
            .collect()
    }

    fn line_of_caret(&self) -> usize {
        self.text[..self.caret]
            .iter()
            .filter(|character| **character == '\n')
            .count()
    }

    fn move_line(&mut self, distance: isize) {
        let (lines, line) = (self.lines(), self.line_of_caret());
        let column = self.caret - lines[line].0;
        if let Some(&(start, end)) = line.checked_add_signed(distance).and_then(|line| lines.get(line)) {
            self.caret = (start + column).min(end);
        }
    }

    fn press(&mut self, key: u16) {
        match key {
            key::BACKSPACE | key::DELETE if self.erase_selection() => {}
            key::BACKSPACE if self.caret > 0 => {
                self.caret -= 1;
                self.text.remove(self.caret);
            }
            key::DELETE if self.caret < self.text.len() => drop(self.text.remove(self.caret)),
            key::LEFT => self.caret = self.caret.saturating_sub(1),
            key::RIGHT => self.caret = (self.caret + 1).min(self.text.len()),
            key::UP => self.move_line(-1),
            key::DOWN => self.move_line(1),
            key::HOME => self.caret = self.lines()[self.line_of_caret()].0,
            key::END => self.caret = self.lines()[self.line_of_caret()].1,
            _ => return,
        }
        self.is_selected = false;
    }

    fn text(&self) -> String {
        self.text.iter().collect()
    }
}

enum Outcome {
    Accepted,
    Cancelled,
}

/// 部品の位置。
struct Layout {
    unit: f32,
    panel: Rect,
    field: Rect,
    accept: Rect,
    cancel: Rect,
}

impl Layout {
    fn new(width: i32, height: i32, is_multiline: bool) -> Self {
        let unit = height as f32 / BASE_HEIGHT as f32;
        let scaled = |length: i32| (length as f32 * unit) as i32;
        let field_height = scaled(if is_multiline { 150 } else { 44 });
        let panel_width = scaled(760).min(width);
        // 画面の下側は、スマートフォンのキーボードで隠れる。
        let panel = Rect::new(
            (width - panel_width) / 2,
            scaled(60),
            panel_width,
            field_height + scaled(170),
        );
        let margin = scaled(24);
        let field = Rect::new(
            panel.left + margin,
            panel.top + scaled(88),
            panel.width() - margin * 2,
            field_height,
        );
        let button = |index: i32| {
            let (width, height) = (scaled(150), scaled(42));
            Rect::new(
                field.right - (width + scaled(12)) * index - width,
                field.bottom + scaled(20),
                width,
                height,
            )
        };
        Self {
            unit,
            panel,
            field,
            accept: button(1),
            cancel: button(0),
        }
    }

    fn scaled(&self, length: i32) -> i32 {
        (length as f32 * self.unit) as i32
    }

    fn font(&self) -> std::rc::Rc<Font> {
        label_font(self.scaled(24))
    }

    fn line_height(&self) -> i32 {
        self.scaled(34)
    }
}

/// 枠や説明に使うフォント。
pub(crate) fn label_font(height: i32) -> std::rc::Rc<Font> {
    engine().fonts.open(&FontSpec {
        face: FACES.into(),
        height,
        ..Default::default()
    })
}

fn units(text: &[char]) -> Vec<u16> {
    text.iter().collect::<String>().encode_utf16().collect()
}

/// 漢字の中央が `area` の中央の高さに来る、文字の上端。
pub(crate) fn centered_top(font: &Font, area: Rect) -> i32 {
    /// 漢字の中央の、基準線からの高さ。文字の大きさに対する割合。
    const MIDDLE: f32 = 0.38;
    let size = font.text_size(&[]).1;
    (area.top + area.bottom) / 2 + (size as f32 * MIDDLE).round() as i32 - font.ascent()
}

pub(crate) fn draw_text(
    screen: &mut Bitmap,
    font: &Font,
    clip: Rect,
    position: (i32, i32),
    text: &[u16],
    color: u32,
) {
    let style = TextStyle {
        color: color & 0x00ff_ffff,
        opacity: 255,
        is_smooth: true,
        shadow_level: 0,
        shadow_color: 0,
        shadow_width: 0,
        shadow_offset: (0, 0),
    };
    font.draw_text(
        screen,
        clip,
        position,
        text,
        &style,
        Surface::Opaque { hold_alpha: true },
    );
}

struct TextBox<'a> {
    request: Request<'a>,
    editor: Editor,
    layout: Layout,
    font: std::rc::Rc<Font>,
}

impl TextBox<'_> {
    /// 表示を始める行と、横にずらす幅。カーソルが見えるように決める。
    fn scroll(&self) -> (usize, i32) {
        let field = self.layout.field;
        let rows = (field.height() / self.layout.line_height()).max(1) as usize;
        let line = self.editor.line_of_caret();
        let start = self.editor.lines()[line].0;
        let before = [
            &self.editor.text[start..self.editor.caret],
            &self.editor.composing,
        ]
        .concat();
        let width = self.font.text_size(&units(&before)).0;
        (
            (line + 1).saturating_sub(rows),
            (width - field.width() + self.layout.scaled(24)).max(0),
        )
    }

    /// 枠の中だけを描き、カーソルの位置を返す。
    fn draw(&self, screen: &mut Bitmap) -> Rect {
        let Self {
            request,
            editor,
            layout,
            font,
        } = self;
        let bounds = layout.panel.intersect(&screen.bounds());
        screen.fill(bounds, PANEL_COLOR);
        let left = layout.field.left;
        let captions = [(request.caption, 14), (request.prompt, 48)];
        for (text, top) in captions {
            let text: Vec<u16> = text.encode_utf16().collect();
            draw_text(
                screen,
                font,
                bounds,
                (left, layout.panel.top + layout.scaled(top)),
                &text,
                LIGHT_TEXT,
            );
        }
        for (area, text) in [(layout.accept, "決定"), (layout.cancel, "キャンセル")] {
            let text: Vec<u16> = text.encode_utf16().collect();
            let width = font.text_size(&text).0;
            screen.fill(area, BUTTON_COLOR);
            let position = ((area.left + area.right - width) / 2, centered_top(font, area));
            draw_text(screen, font, bounds, position, &text, LIGHT_TEXT);
        }

        screen.fill(layout.field, FIELD_COLOR);
        let (first, shift) = self.scroll();
        let field = layout.field;
        let left = field.left + layout.scaled(8) - shift;
        let mut caret = Rect::default();
        for (row, (index, (start, end))) in editor.lines().into_iter().enumerate().skip(first).enumerate() {
            let top = field.top + layout.scaled(5) + row as i32 * layout.line_height();
            let mut line = editor.text[start..end].to_vec();
            if index == editor.line_of_caret() {
                let column = editor.caret - start;
                let before = left + font.text_size(&units(&line[..column])).0;
                line.splice(column..column, editor.composing.iter().copied());
                let after = left + font.text_size(&units(&line[..column + editor.composing.len()])).0;
                let underline = Rect::new(before, top + layout.scaled(30), after - before, layout.scaled(2));
                screen.fill(underline.intersect(&field), DARK_TEXT);
                caret = Rect::new(after, top, layout.scaled(2).max(1), layout.scaled(30)).intersect(&field);
            }
            let line = units(&line);
            let row = Rect::new(left, top, font.text_size(&line).0, layout.scaled(30));
            if editor.is_selected {
                screen.fill(row.intersect(&field), SELECTION_COLOR);
            }
            draw_text(
                screen,
                font,
                field,
                (left, centered_top(font, row)),
                &line,
                DARK_TEXT,
            );
        }
        screen.fill(caret, CARET_COLOR);
        caret
    }

    /// 押した場所にカーソルを移す。
    fn point(&mut self, x: i32, y: i32) {
        let (first, shift) = self.scroll();
        let row = ((y - self.layout.field.top) / self.layout.line_height()).max(0) as usize;
        let lines = self.editor.lines();
        let (start, end) = lines[(first + row).min(lines.len() - 1)];
        let distance = x - self.layout.field.left - self.layout.scaled(8) + shift;
        let is_before =
            |&position: &usize| self.font.text_size(&units(&self.editor.text[start..position])).0 <= distance;
        self.editor.caret = (start..=end).take_while(is_before).last().unwrap_or(start);
        self.editor.is_selected = false;
    }

    fn press_with_control(&mut self, key: u16) {
        let platform = &engine().platform;
        match key {
            key::A => self.editor.is_selected = !self.editor.text.is_empty(),
            key::C | key::X if self.editor.is_selected => {
                platform.set_clipboard_text(&self.editor.text());
                if key == key::X {
                    self.editor.erase_selection();
                }
            }
            key::V => self.editor.insert(&platform.clipboard_text().unwrap_or_default()),
            _ => {}
        }
    }

    fn receive(&mut self, input: Input) -> Option<Outcome> {
        match input {
            Input::Compose { text } => self.editor.compose(&text),
            Input::KeyPress { text } => self.editor.insert(&text.replace(['\r', '\n'], "")),
            // 変換中のキーは、日本語入力の操作に使われている。
            Input::KeyDown { .. } if !self.editor.composing.is_empty() => {}
            Input::KeyDown { key, repeat } => {
                let is_control = engine().is_key_down(key::CONTROL);
                match key {
                    key::ENTER if !repeat && (is_control || !self.request.is_multiline) => {
                        return Some(Outcome::Accepted);
                    }
                    key::ENTER => self.editor.insert("\n"),
                    key::ESCAPE => return Some(Outcome::Cancelled),
                    key if is_control => self.press_with_control(key),
                    key => self.editor.press(key),
                }
            }
            Input::MouseDown {
                x,
                y,
                button: MouseButton::Left,
            } => {
                if self.layout.accept.contains(x, y) {
                    return Some(Outcome::Accepted);
                }
                if self.layout.cancel.contains(x, y) {
                    return Some(Outcome::Cancelled);
                }
                if self.layout.field.contains(x, y) {
                    self.point(x, y);
                }
            }
            Input::Back => return Some(Outcome::Cancelled),
            Input::Close => {
                engine().terminate();
                return Some(Outcome::Cancelled);
            }
            input @ (Input::Suspend | Input::Activate(_)) => engine().inputs.borrow_mut().push(input),
            _ => {}
        }
        None
    }
}

/// ゲームを進めながら、入力が終わるまで待つ。取り消されたときは `None`。
pub fn ask(request: Request) -> Option<String> {
    let engine = engine();
    let platform = &engine.platform;
    let mut screen = engine.windows.bounds()?;
    let layout_for = |screen: Rect, is_multiline| Layout::new(screen.width(), screen.height(), is_multiline);
    let layout = layout_for(screen, request.is_multiline);
    let editor = Editor::new(&request.initial.replace('\r', ""), request.is_multiline);
    let mut text_box = TextBox {
        request,
        editor,
        font: layout.font(),
        layout,
    };
    platform.change_window(WindowChange::Cursor(CursorShape::Arrow));
    let mut is_changed = true;
    let outcome = 'editing: loop {
        let current = engine.windows.bounds().unwrap_or(screen);
        if std::mem::replace(&mut screen, current) != current {
            text_box.layout = layout_for(screen, text_box.request.is_multiline);
            text_box.font = text_box.layout.font();
            is_changed = true;
        }
        // ゲームが別のものを手前に開いて閉じた後は、もう一度出す。
        if std::mem::take(&mut is_changed) || !engine.windows.has_front() {
            let mut picture = Bitmap::new(screen.width(), screen.height(), 0);
            let caret = text_box.draw(&mut picture);
            let area = text_box.layout.panel.intersect(&screen);
            engine.windows.show_front(Front::TextBox { picture, area });
            engine.windows.set_text_input(Some(caret));
        }
        for input in platform.wait() {
            is_changed = true;
            if let Some(outcome) = text_box.receive(input) {
                break 'editing outcome;
            }
        }
        engine.advance();
        if engine.is_terminating() {
            break Outcome::Cancelled;
        }
    };
    engine.windows.close_front();
    engine.windows.set_text_input(None);
    if !engine.is_terminating() {
        engine.windows.redraw();
    }
    matches!(outcome, Outcome::Accepted).then(|| text_box.editor.text())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_the_selected_text() {
        let mut editor = Editor::new("古い", false);
        editor.insert("新しい\n名前");
        assert_eq!(editor.text(), "新しい名前");
        editor.press(key::BACKSPACE);
        editor.press(key::HOME);
        editor.press(key::DELETE);
        assert_eq!(editor.text(), "しい名");
    }

    #[test]
    fn composing_replaces_the_selected_text() {
        let mut editor = Editor::new("古い", false);
        editor.compose("");
        assert_eq!(editor.text(), "古い");
        editor.compose("あたら");
        assert_eq!(editor.text(), "");
    }

    #[test]
    fn moves_between_lines() {
        let mut editor = Editor::new("一二三\n四\n五六", true);
        editor.press(key::UP);
        assert_eq!(editor.caret, 5);
        editor.press(key::UP);
        editor.insert("／");
        assert_eq!(editor.text(), "一／二三\n四\n五六");
        assert_eq!(editor.lines(), [(0, 4), (5, 6), (7, 9)]);
    }
}
