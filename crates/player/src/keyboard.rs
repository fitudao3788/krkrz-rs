//! キーを、スクリプトの使う仮想キーコードに直す。

use winit::keyboard::KeyCode;

pub const LEFT_BUTTON: u16 = 0x01;
pub const RIGHT_BUTTON: u16 = 0x02;
pub const MIDDLE_BUTTON: u16 = 0x04;

pub fn virtual_key(code: KeyCode) -> Option<u16> {
    use KeyCode::*;
    const LETTERS: [KeyCode; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ,
        KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    const DIGITS: [KeyCode; 10] = [
        Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ];
    const NUMPAD: [KeyCode; 10] = [
        Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9,
    ];
    const FUNCTIONS: [KeyCode; 12] = [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12];
    for (keys, first) in [
        (&LETTERS[..], 0x41),
        (&DIGITS, 0x30),
        (&NUMPAD, 0x60),
        (&FUNCTIONS, 0x70),
    ] {
        if let Some(position) = keys.iter().position(|key| *key == code) {
            return Some(first + position as u16);
        }
    }
    Some(match code {
        Backspace => 0x08,
        Tab => 0x09,
        Enter | NumpadEnter => 0x0d,
        ShiftLeft | ShiftRight => 0x10,
        ControlLeft | ControlRight => 0x11,
        AltLeft | AltRight => 0x12,
        Pause => 0x13,
        CapsLock => 0x14,
        Escape => 0x1b,
        Convert => 0x1c,
        NonConvert => 0x1d,
        Space => 0x20,
        PageUp => 0x21,
        PageDown => 0x22,
        End => 0x23,
        Home => 0x24,
        ArrowLeft => 0x25,
        ArrowUp => 0x26,
        ArrowRight => 0x27,
        ArrowDown => 0x28,
        PrintScreen => 0x2c,
        Insert => 0x2d,
        Delete => 0x2e,
        ContextMenu => 0x5d,
        NumpadMultiply => 0x6a,
        NumpadAdd => 0x6b,
        NumpadSubtract => 0x6d,
        NumpadDecimal => 0x6e,
        NumpadDivide => 0x6f,
        NumLock => 0x90,
        ScrollLock => 0x91,
        Semicolon => 0xba,
        Equal => 0xbb,
        Comma => 0xbc,
        Minus => 0xbd,
        Period => 0xbe,
        Slash => 0xbf,
        Backquote => 0xc0,
        BracketLeft => 0xdb,
        Backslash | IntlYen => 0xdc,
        BracketRight => 0xdd,
        Quote => 0xde,
        IntlBackslash | IntlRo => 0xe2,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_windows_codes() {
        let codes = [
            KeyCode::KeyZ,
            KeyCode::Digit9,
            KeyCode::Numpad1,
            KeyCode::F12,
            KeyCode::Enter,
            KeyCode::PageUp,
        ];
        assert_eq!(
            codes.map(virtual_key),
            [0x5a, 0x39, 0x61, 0x7b, 0x0d, 0x21].map(Some)
        );
        assert_eq!(virtual_key(KeyCode::MediaPlayPause), None);
    }
}
