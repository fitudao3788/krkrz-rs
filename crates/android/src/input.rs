//! `PlayerActivity` が受け取った操作を、ゲームに伝える。

use krkrz_player::{Controls, TouchPhase, pad};

use crate::java::Java;

/// パッドを押している間、繰り返しのために待つ時間 (ミリ秒)。
const HELD_WAIT: &str = "10";
/// 何か届くまで待つ。
const ENDLESS_WAIT: &str = "";

/// Android のキーの番号を、スクリプトの使う仮想キーコードに直す。
fn virtual_key(code: u16) -> Option<u16> {
    Some(match code {
        7..=16 => 0x30 + code - 7,
        29..=54 => 0x41 + code - 29,
        131..=142 => 0x70 + code - 131,
        144..=153 => 0x60 + code - 144,
        19 => 0x26,
        20 => 0x28,
        21 => 0x25,
        22 => 0x27,
        23 | 66 | 160 => 0x0d,
        55 => 0xbc,
        56 => 0xbe,
        57 | 58 => 0x12,
        59 | 60 => 0x10,
        61 => 0x09,
        62 => 0x20,
        67 => 0x08,
        68 => 0xc0,
        69 => 0xbd,
        70 => 0xbb,
        71 => 0xdb,
        72 => 0xdd,
        73 => 0xdc,
        74 => 0xba,
        75 => 0xde,
        76 => 0xbf,
        92 => 0x21,
        93 => 0x22,
        111 => 0x1b,
        112 => 0x2e,
        113 | 114 => 0x11,
        115 => 0x14,
        122 => 0x24,
        123 => 0x23,
        124 => 0x2d,
        154 => 0x6f,
        155 => 0x6a,
        156 => 0x6d,
        157 => 0x6b,
        158 => 0x6e,
        _ => return None,
    })
}

/// Android のキーの番号を、パッド用のキーに直す。
fn pad_key(code: u16) -> Option<u16> {
    let number = match code {
        19 => return Some(pad::UP),
        20 => return Some(pad::DOWN),
        21 => return Some(pad::LEFT),
        22 => return Some(pad::RIGHT),
        96 => 0,
        97 => 1,
        99 => 2,
        100 => 3,
        102 => 4,
        103 => 5,
        109 => 6,
        108 => 7,
        106 => 8,
        107 => 9,
        _ => return None,
    };
    Some(pad::FIRST_BUTTON + number)
}

/// 種類と中身を、タブで区切った 1 つの操作。
fn receive(controls: &mut Controls, input: &str) -> Option<()> {
    let (kind, content) = input.split_once('\t')?;
    let mut parts = content.split('\t');
    match kind {
        "touch" => {
            let id = parts.next()?.parse().ok()?;
            let phase = match parts.next()? {
                "down" => TouchPhase::Started,
                "move" => TouchPhase::Moved,
                "up" => TouchPhase::Ended,
                _ => TouchPhase::Cancelled,
            };
            let (x, y) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
            controls.touch(id, phase, x, y);
        }
        "press" => {
            let key = virtual_key(parts.next()?.parse().ok()?);
            let repeat = parts.next()? == "true";
            key.into_iter().for_each(|key| controls.press_key(key, repeat));
            controls.enter_text(parts.next()?);
        }
        "release" => controls.release_key(virtual_key(content.parse().ok()?)?),
        "pad" => controls.set_pad(pad_key(parts.next()?.parse().ok()?)?, parts.next()? == "true"),
        "tilt" => {
            controls.tilt_across(parts.next()?.parse().ok()?);
            controls.tilt_along(parts.next()?.parse().ok()?);
        }
        "release_all" => controls.release_pad(),
        "text" => {
            controls.compose("");
            controls.enter_text(content);
        }
        "compose" => controls.compose(content),
        "cover" => controls.cover(content.parse().ok()?),
        "back" => controls.go_back(),
        _ => return None,
    }
    Some(())
}

/// 読み続ける。
pub fn read(java: Java, mut controls: Controls) {
    loop {
        let wait = if controls.is_pad_held() {
            HELD_WAIT
        } else {
            ENDLESS_WAIT
        };
        let Ok(input) = java.call("nextInput", wait, "") else {
            return;
        };
        receive(&mut controls, &input);
        controls.repeat_pad();
    }
}
