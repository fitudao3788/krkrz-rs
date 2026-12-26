//! PC につないだゲームパッドを読む。

use std::{thread, time::Duration};

use gilrs::{Axis, Button, Event, EventType, Gilrs};

use crate::controls::{Controls, pad};

const POLL_INTERVAL: Duration = Duration::from_millis(8);

fn key_of(button: Button) -> Option<u16> {
    let number = match button {
        Button::DPadLeft => return Some(pad::LEFT),
        Button::DPadUp => return Some(pad::UP),
        Button::DPadRight => return Some(pad::RIGHT),
        Button::DPadDown => return Some(pad::DOWN),
        Button::South => 0,
        Button::East => 1,
        Button::West => 2,
        Button::North => 3,
        Button::LeftTrigger => 4,
        Button::RightTrigger => 5,
        Button::Select => 6,
        Button::Start => 7,
        Button::LeftThumb => 8,
        Button::RightThumb => 9,
        _ => return None,
    };
    Some(pad::FIRST_BUTTON + number)
}

fn receive(controls: &mut Controls, event: EventType) {
    match event {
        EventType::ButtonPressed(button, _) => key_of(button)
            .into_iter()
            .for_each(|key| controls.set_pad(key, true)),
        EventType::ButtonReleased(button, _) => key_of(button)
            .into_iter()
            .for_each(|key| controls.set_pad(key, false)),
        EventType::AxisChanged(Axis::LeftStickX, value, _) => controls.tilt_across(value),
        EventType::AxisChanged(Axis::LeftStickY, value, _) => controls.tilt_along(value),
        EventType::Disconnected => controls.release_pad(),
        _ => {}
    }
}

/// 読み続ける。パッドがなくても遊べる。
pub fn read(mut controls: Controls) {
    let Ok(mut pads) = Gilrs::new() else { return };
    loop {
        while let Some(Event { event, .. }) = pads.next_event() {
            // ウィンドウが操作の対象でなければ、離したことだけを伝える。
            if controls.is_active()
                || !matches!(event, EventType::ButtonPressed(..) | EventType::AxisChanged(..))
            {
                receive(&mut controls, event);
            }
        }
        controls.repeat_pad();
        thread::sleep(POLL_INTERVAL);
    }
}
