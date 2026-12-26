//! ウィンドウのイベントとは別に届く操作を、ゲームに送る。

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use krkrz_core::platform::Input;
use winit::event::TouchPhase;

use crate::{
    bridge::{Message, Shared},
    timing::DisplayTiming,
};

const CONTROL_KEY: u16 = 0x11;

/// krkrz のパッド用のキー。
pub mod pad {
    pub const LEFT: u16 = 0x1b5;
    pub const UP: u16 = 0x1b6;
    pub const RIGHT: u16 = 0x1b7;
    pub const DOWN: u16 = 0x1b8;
    /// 下、右、左、上のボタン、L、R、選択、開始、左右のスティックの順に続く。
    pub const FIRST_BUTTON: u16 = 0x1c0;
    /// どれかが押されていることを表すキー。
    pub(super) const ANY: u16 = 0x1df;
}

const REPEAT_DELAY: Duration = Duration::from_millis(500);
const REPEAT_INTERVAL: Duration = Duration::from_millis(30);
/// スティックをこれより倒したら、方向キーとみなす。
const TILT: f32 = 0.5;

pub struct Controls {
    shared: Arc<Shared>,
    /// 押されているパッドのキーと、次に繰り返す時刻。
    held: HashMap<u16, Instant>,
}

impl Controls {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            held: HashMap::new(),
        }
    }

    /// 画面が書き換わる時刻の知らせ先。
    pub fn display_timing(&self) -> DisplayTiming {
        self.shared.timing.clone()
    }

    /// ウィンドウが操作の対象になっているかどうか。
    pub fn is_active(&self) -> bool {
        self.shared.is_active()
    }

    pub fn set_pad(&mut self, key: u16, is_down: bool) {
        if is_down == self.held.contains_key(&key) {
            return;
        }
        if is_down {
            self.held.insert(key, Instant::now() + REPEAT_DELAY);
            self.shared.send(Input::KeyDown { key, repeat: false });
        } else {
            self.held.remove(&key);
            self.shared.send(Input::KeyUp { key });
        }
        self.shared.set_key(key, is_down);
        self.shared.set_key(pad::ANY, !self.held.is_empty());
    }

    /// 右を正とする傾き。
    pub fn tilt_across(&mut self, value: f32) {
        self.set_pad(pad::LEFT, value < -TILT);
        self.set_pad(pad::RIGHT, value > TILT);
    }

    /// 上を正とする傾き。
    pub fn tilt_along(&mut self, value: f32) {
        self.set_pad(pad::DOWN, value < -TILT);
        self.set_pad(pad::UP, value > TILT);
    }

    pub fn release_pad(&mut self) {
        let held: Vec<u16> = self.held.keys().copied().collect();
        held.into_iter().for_each(|key| self.set_pad(key, false));
    }

    pub fn is_pad_held(&self) -> bool {
        !self.held.is_empty()
    }

    /// 押したままのパッドのキーを、時間が来ていれば繰り返す。
    pub fn repeat_pad(&mut self) {
        let now = Instant::now();
        for (&key, next) in &mut self.held {
            if now >= *next {
                *next = now + REPEAT_INTERVAL;
                self.shared.send(Input::KeyDown { key, repeat: true });
            }
        }
    }

    pub fn press_key(&self, key: u16, repeat: bool) {
        self.shared.set_key(key, true);
        self.shared.send(Input::KeyDown { key, repeat });
    }

    pub fn release_key(&self, key: u16) {
        self.shared.set_key(key, false);
        self.shared.send(Input::KeyUp { key });
    }

    /// 決まった文字。
    pub fn enter_text(&self, text: &str) {
        if !text.is_empty() && !self.shared.is_key_down(CONTROL_KEY) {
            self.shared.send(Input::KeyPress { text: text.into() });
        }
    }

    /// 変換中の文字。
    pub fn compose(&self, text: &str) {
        self.shared.send(Input::Compose { text: text.into() });
    }

    /// ウィンドウの上の位置で表した、指の動き。
    pub fn touch(&self, id: u64, phase: TouchPhase, x: f64, y: f64) {
        self.shared.tell(Message::Touch { id, phase, x, y });
    }

    /// 画面のキーボードが、ウィンドウの下端からこの高さまでを隠した。
    pub fn cover(&self, height: u32) {
        self.shared.tell(Message::Cover(height));
    }

    pub fn go_back(&self) {
        self.shared.send(Input::Back);
    }
}
