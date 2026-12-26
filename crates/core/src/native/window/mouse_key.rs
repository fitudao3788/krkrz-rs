//! 方向キーでマウスカーソルを動かす、`useMouseKey` の機能。

use std::cell::Cell;

use crate::{engine::engine, platform::MouseButton};

const INTERVAL: u64 = 50;
/// 押し始めてから、続けて動き出すまでの時間。
const FIRST_INTERVAL: u64 = 150;
const MAXIMUM_SPEED: i32 = 30;
const SHIFT_SPEED: i32 = 40;

const SHIFT: u16 = 0x10;
/// キーボードの方向キーと、ゲームパッドの方向キー。
const LEFT: [u16; 2] = [0x25, 0x1b5];
const UP: [u16; 2] = [0x26, 0x1b6];
const RIGHT: [u16; 2] = [0x27, 0x1b7];
const DOWN: [u16; 2] = [0x28, 0x1b8];

/// ボタンの代わりになるキー。
pub fn button_for(key: u16) -> Option<MouseButton> {
    match key {
        0x0d | 0x20 | 0x1c0 => Some(MouseButton::Left),
        0x1b | 0x1c1 => Some(MouseButton::Right),
        _ => None,
    }
}

pub fn is_direction(key: u16) -> bool {
    [LEFT, UP, RIGHT, DOWN].iter().any(|keys| keys.contains(&key))
}

#[derive(Default)]
pub struct MouseKey {
    speed: Cell<(i32, i32)>,
    next: Cell<u64>,
}

fn accelerate(speed: i32, is_less: bool, is_more: bool, is_fast: bool) -> i32 {
    match (is_less, is_more) {
        (true, false) if is_fast => -SHIFT_SPEED,
        (false, true) if is_fast => SHIFT_SPEED,
        (true, false) => (speed.min(0) - 2).max(-MAXIMUM_SPEED),
        (false, true) => (speed.max(0) + 2).min(MAXIMUM_SPEED),
        _ => speed - speed.signum(),
    }
}

impl MouseKey {
    /// 動かすときは、その距離を返す。
    pub fn advance(&self, now: u64) -> Option<(i32, i32)> {
        let engine = engine();
        let is_down = |keys: [u16; 2]| keys.iter().any(|&key| engine.is_key_down(key));
        let (left, up, right, down) = (is_down(LEFT), is_down(UP), is_down(RIGHT), is_down(DOWN));
        if !(left || up || right || down) {
            self.speed.set((0, 0));
            self.next.set(0);
            return None;
        }
        if now < self.next.get() {
            return None;
        }
        let is_start = self.next.get() == 0;
        self.next
            .set(now + if is_start { FIRST_INTERVAL } else { INTERVAL });
        let is_fast = engine.is_key_down(SHIFT);
        let (x, y) = self.speed.get();
        let (x, y) = (
            accelerate(x, left, right, is_fast),
            accelerate(y, up, down, is_fast),
        );
        self.speed.set((x, y));
        Some((x >> 1, y >> 1))
    }
}
