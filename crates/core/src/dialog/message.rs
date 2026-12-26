//! 知らせと質問。

use std::cell::RefCell;

use krkrz_graphics::Rect;

use super::{ACCEPTED, Align, CANCELLED, Control, Dialog, Event, Kind, finish, wait};
use crate::{engine::engine, platform::Question};

const YES: i64 = 6;
const NO: i64 = 7;

/// 以下の長さは、ダイアログ用の単位で表す。
const MARGIN: i32 = 10;
const LINE_HEIGHT: i32 = 8;
const LETTER_WIDTH: i32 = 8;
const TEXT_WIDTHS: (i32, i32) = (140, 280);
/// これより長い文章は、送って読む欄に入れる。
const MOST_LINES: i32 = 18;
const BUTTON_SIZE: (i32, i32) = (54, 16);
const BUTTON_GAP: i32 = 6;

const TEXT_ID: i64 = -1;

/// ボタンの番号と文字。番号は Windows の `MessageBox` の返り値と同じ。
type Button = (i64, &'static str);

/// Windows の `MessageBox` の種類に合わせたボタンの並び。
fn buttons_for(kind: i64) -> &'static [Button] {
    match kind & 0xf {
        1 => &[(ACCEPTED, "OK"), (CANCELLED, "キャンセル")],
        2 => &[(3, "中止"), (4, "再試行"), (5, "無視")],
        3 => &[(YES, "はい"), (NO, "いいえ"), (CANCELLED, "キャンセル")],
        4 => &[(YES, "はい"), (NO, "いいえ")],
        5 => &[(4, "再試行"), (CANCELLED, "キャンセル")],
        _ => &[(ACCEPTED, "OK")],
    }
}

/// 文章の、行の数と一番長い行の幅。半角は全角の半分の幅とみなす。
fn measure(text: &str) -> (i32, i32) {
    let width_of = |line: &str| -> i32 {
        let halves = line.chars().map(|letter| if letter.is_ascii() { 1 } else { 2 });
        // 折り返しの端数に備えて、少し余らせる。
        halves.sum::<i32>() * LETTER_WIDTH / 2 + LETTER_WIDTH
    };
    let longest = text.lines().map(width_of).max().unwrap_or(0);
    let width = longest.clamp(TEXT_WIDTHS.0, TEXT_WIDTHS.1);
    let rows = text
        .lines()
        .map(|line| ((width_of(line) + width - 1) / width).max(1));
    (rows.sum::<i32>().max(1), width)
}

fn build(buttons: &[Button], default: usize, text: &str, caption: &str) -> Dialog {
    let (lines, width) = measure(text);
    let count = buttons.len() as i32;
    let buttons_width = BUTTON_SIZE.0 * count + BUTTON_GAP * (count - 1);
    let width = width.max(buttons_width);
    let is_long = lines > MOST_LINES;
    let (kind, height) = if is_long {
        let kind = Kind::Field {
            is_multiline: true,
            is_read_only: true,
        };
        (kind, MOST_LINES * LINE_HEIGHT)
    } else {
        let kind = Kind::Label {
            align: Align::Left,
            is_centered: false,
            is_sunken: false,
        };
        (kind, lines * LINE_HEIGHT)
    };
    let mut controls = vec![Control::new(
        TEXT_ID,
        kind,
        Rect::new(MARGIN, MARGIN, width, height),
        text,
    )];
    let size = (width + MARGIN * 2, height + MARGIN * 3 + BUTTON_SIZE.1);
    let first = size.0 - MARGIN - buttons_width;
    for (index, (id, label)) in buttons.iter().enumerate() {
        let left = first + (BUTTON_SIZE.0 + BUTTON_GAP) * index as i32;
        let area = Rect::new(left, height + MARGIN * 2, BUTTON_SIZE.0, BUTTON_SIZE.1);
        let is_default = index == default;
        controls.push(Control::new(*id, Kind::Button { is_default }, area, label));
    }
    let mut dialog = Dialog::new(caption, size, 9, controls);
    dialog.focus(buttons[default].0);
    dialog
}

/// `kind` は Windows の `MessageBox` の種類。押されたボタンの番号を返す。表示できなければ `None`。
fn ask_with_buttons(kind: i64, text: &str, caption: &str) -> Option<i64> {
    let buttons = buttons_for(kind);
    let default = ((kind >> 8 & 0xf) as usize).min(buttons.len() - 1);
    let dialog = RefCell::new(build(buttons, default, text, caption));
    let answer = loop {
        match wait(&dialog)? {
            // 閉じるボタンなど。取り消せない質問では、最後の選択肢とみなす。
            Event::Command { id: CANCELLED, .. } => {
                let has_cancel = buttons.iter().any(|(id, _)| *id == CANCELLED);
                break if has_cancel {
                    CANCELLED
                } else {
                    buttons[buttons.len() - 1].0
                };
            }
            Event::Command { id, .. } if buttons.iter().any(|(button, _)| *button == id) => break id,
            _ => {}
        }
    };
    finish();
    Some(answer)
}

/// Windows の `MessageBox` と同じ番号で、種類を受け取り、答えを返す。
pub fn ask_message(kind: i64, text: &str, caption: &str) -> i64 {
    let engine = engine();
    if engine.platform.has_user()
        && let Some(answer) = ask_with_buttons(kind, text, caption)
    {
        return answer;
    }
    let buttons = buttons_for(kind);
    let question = if buttons.len() == 1 {
        Question::Inform
    } else {
        Question::YesNo
    };
    let is_accepted = !engine.is_terminating() && engine.platform.ask(question, text, caption);
    let chosen = if is_accepted { 0 } else { buttons.len() - 1 };
    buttons[chosen].0
}

/// ゲームを進めながら、知らせや質問を見せて答えを待つ。
pub fn ask(question: Question, text: &str, caption: &str) -> bool {
    let kind = match question {
        Question::Inform => 0,
        Question::YesNo => 4,
    };
    matches!(ask_message(kind, text, caption), ACCEPTED | YES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_the_text() {
        assert_eq!(measure("短い"), (1, TEXT_WIDTHS.0));
        let (lines, width) = measure(&"あ".repeat(50));
        assert_eq!((lines, width), (2, TEXT_WIDTHS.1));
        assert_eq!(measure("一\n\n三").0, 3);
    }

    #[test]
    fn puts_buttons_inside() {
        for kind in 0..6 {
            let buttons = buttons_for(kind);
            let dialog = build(buttons, buttons.len() - 1, "文章", "表題");
            assert_eq!(dialog.focus, Some(buttons.len()));
            let bounds = Rect::new(0, 0, dialog.size.0, dialog.size.1);
            assert!(
                dialog
                    .controls
                    .iter()
                    .all(|control| bounds.contains_rect(&control.area))
            );
        }
    }
}
