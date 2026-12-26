//! 指の操作をマウスの操作に直す。
//!
//! 画面の上端から下に動かすと、メニューを開く。
//! 1 本で触れると左クリック、動かすとドラッグ。2 本で触れると右クリック、2 本のまま上下に動かすとホイール。

use krkrz_core::platform::{Input, MouseButton};
use winit::event::TouchPhase;

/// これより動いたら、クリックではなくドラッグとして扱う (画像の上での距離)。
const DRAG_DISTANCE: i32 = 12;
/// ホイールを 1 段動かす距離。
const WHEEL_DISTANCE: i32 = 40;
const WHEEL_STEP: i32 = 120;

#[derive(Default)]
pub struct Touch {
    finger: Option<Finger>,
}

struct Finger {
    id: u64,
    start: (i32, i32),
    gesture: Gesture,
}

#[derive(Clone, Copy)]
enum Gesture {
    /// まだ何の操作か決まっていない。
    Tap,
    Drag,
    /// 2 本目の指の番号と、最後にホイールを動かした高さ。
    Pair {
        id: u64,
        y: i32,
        has_scrolled: bool,
    },
    /// 残りの指を離すのを待っている。
    Done,
}

impl Touch {
    /// `menu_edge` は、下に動かすとメニューを開く範囲の下端。開けないときは `None`。
    pub fn receive(
        &mut self,
        id: u64,
        phase: TouchPhase,
        (x, y): (i32, i32),
        menu_edge: Option<i32>,
    ) -> Vec<Input> {
        let button = MouseButton::Left;
        let Some(finger) = &mut self.finger else {
            if phase == TouchPhase::Started {
                self.finger = Some(Finger {
                    id,
                    start: (x, y),
                    gesture: Gesture::Tap,
                });
                return vec![Input::MouseMove { x, y }];
            }
            return Vec::new();
        };
        let (start_x, start_y) = finger.start;
        let is_first = finger.id == id;
        let is_up = matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled);
        let gesture = finger.gesture;
        let mut inputs = Vec::new();
        match gesture {
            Gesture::Tap if !is_first && phase == TouchPhase::Started => {
                finger.gesture = Gesture::Pair {
                    id,
                    y,
                    has_scrolled: false,
                }
            }
            Gesture::Tap if is_first && phase == TouchPhase::Moved => {
                let (right, down) = (x - start_x, y - start_y);
                if down >= DRAG_DISTANCE && down > right.abs() && menu_edge.is_some_and(|edge| start_y < edge)
                {
                    finger.gesture = Gesture::Done;
                    inputs.push(Input::OpenMenu);
                } else if right.abs().max(down.abs()) >= DRAG_DISTANCE {
                    finger.gesture = Gesture::Drag;
                    inputs.extend([
                        Input::MouseDown {
                            x: start_x,
                            y: start_y,
                            button,
                        },
                        Input::MouseMove { x, y },
                    ]);
                }
            }
            Gesture::Tap if is_first && phase == TouchPhase::Ended => {
                inputs.extend([
                    Input::MouseDown {
                        x: start_x,
                        y: start_y,
                        button,
                    },
                    Input::MouseUp {
                        x: start_x,
                        y: start_y,
                        button,
                    },
                ]);
            }
            Gesture::Drag if is_first && phase == TouchPhase::Moved => inputs.push(Input::MouseMove { x, y }),
            Gesture::Drag if is_first && is_up => inputs.push(Input::MouseUp { x, y, button }),
            Gesture::Pair {
                id: second, y: last, ..
            } if id == second && phase == TouchPhase::Moved => {
                let steps = (y - last) / WHEEL_DISTANCE;
                if steps != 0 {
                    finger.gesture = Gesture::Pair {
                        id,
                        y: last + steps * WHEEL_DISTANCE,
                        has_scrolled: true,
                    };
                    inputs.push(Input::Wheel {
                        x: start_x,
                        y: start_y,
                        delta: steps * WHEEL_STEP,
                    });
                }
            }
            Gesture::Pair { has_scrolled, .. } if is_up => {
                finger.gesture = Gesture::Done;
                if !has_scrolled && phase == TouchPhase::Ended {
                    let button = MouseButton::Right;
                    inputs.extend([
                        Input::MouseDown {
                            x: start_x,
                            y: start_y,
                            button,
                        },
                        Input::MouseUp {
                            x: start_x,
                            y: start_y,
                            button,
                        },
                    ]);
                }
            }
            _ => {}
        }
        if is_first && is_up {
            self.finger = None;
            inputs.push(Input::MouseLeave);
        }
        inputs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TouchPhase::*;

    fn play(steps: &[(u64, TouchPhase, (i32, i32))]) -> Vec<Input> {
        let mut touch = Touch::default();
        steps
            .iter()
            .flat_map(|(id, phase, position)| touch.receive(*id, *phase, *position, Some(72)))
            .collect()
    }

    #[test]
    fn swipe_from_the_top_opens_the_menu() {
        let swipe = |x, y| play(&[(1, Started, (10, 20)), (1, Moved, (x, y)), (1, Ended, (x, y))]);
        let (x, y) = (10, 20);
        assert_eq!(
            swipe(12, 60),
            [Input::MouseMove { x, y }, Input::OpenMenu, Input::MouseLeave]
        );
        assert!(!swipe(90, 60).contains(&Input::OpenMenu));
    }

    #[test]
    fn tap_is_a_click() {
        let (x, y, button) = (10, 20, MouseButton::Left);
        let expected = [
            Input::MouseMove { x, y },
            Input::MouseDown { x, y, button },
            Input::MouseUp { x, y, button },
            Input::MouseLeave,
        ];
        assert_eq!(
            play(&[(1, Started, (10, 20)), (1, Moved, (12, 21)), (1, Ended, (12, 21))]),
            expected
        );
    }

    #[test]
    fn second_finger_is_a_right_click() {
        let (x, y, button) = (10, 20, MouseButton::Right);
        let expected = [
            Input::MouseMove { x, y },
            Input::MouseDown { x, y, button },
            Input::MouseUp { x, y, button },
            Input::MouseLeave,
        ];
        let start = [(1, Started, (10, 20)), (2, Started, (90, 90))];
        assert_eq!(
            play(&[&start[..], &[(2, Ended, (90, 90)), (1, Ended, (10, 20))]].concat()),
            expected
        );
        assert_eq!(
            play(&[&start[..], &[(1, Ended, (10, 20)), (2, Ended, (90, 90))]].concat()),
            expected
        );
    }

    #[test]
    fn two_fingers_turn_the_wheel() {
        let steps = [
            (1, Started, (10, 20)),
            (2, Started, (90, 90)),
            (2, Moved, (90, 175)),
            (2, Ended, (90, 175)),
            (1, Ended, (10, 20)),
        ];
        assert_eq!(
            play(&steps),
            [
                Input::MouseMove { x: 10, y: 20 },
                Input::Wheel {
                    x: 10,
                    y: 20,
                    delta: 240
                },
                Input::MouseLeave
            ]
        );
    }

    #[test]
    fn drag_holds_the_button() {
        let button = MouseButton::Left;
        let expected = [
            Input::MouseMove { x: 0, y: 0 },
            Input::MouseDown { x: 0, y: 0, button },
            Input::MouseMove { x: 50, y: 0 },
            Input::MouseUp { x: 60, y: 0, button },
            Input::MouseLeave,
        ];
        assert_eq!(
            play(&[(1, Started, (0, 0)), (1, Moved, (50, 0)), (1, Ended, (60, 0))]),
            expected
        );
    }
}
