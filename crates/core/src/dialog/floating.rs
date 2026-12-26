//! ゲームと並べて動かすダイアログ。ゲームの画面の上に浮かべ、その上での操作だけを受け取る。

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::Rc,
};

use krkrz_tjs2::{Object, Value, WeakObject};

use super::{Dialog, Event, edit, view::View};
use crate::{
    engine::engine,
    events::report,
    menu::to_display,
    platform::{Display, Input, Phase, Picture},
};

/// スクリプトの処理が続いている間に、操作を受け取って画面を更新する間隔。
const PUMP_INTERVAL: u64 = 16;

struct Panel {
    dialog: Rc<RefCell<Dialog>>,
    /// 起きたことを `__receive` で受け取る、スクリプトのダイアログ。
    owner: WeakObject,
    /// 開いている間、ゲームを操作できなくする。
    is_blocking: bool,
}

type Screen = ((i32, i32), Display);

#[derive(Default)]
pub struct Floating {
    /// 奥から手前の順。
    panels: RefCell<Vec<Panel>>,
    /// 一番手前のものが、キーの操作を受け取る。
    is_active: Cell<bool>,
    /// ボタンを離すまで、外に出ても操作を受け取るもの。
    captured: RefCell<Option<Rc<RefCell<Dialog>>>>,
    pointed: RefCell<Option<Rc<RefCell<Dialog>>>>,
    /// ダイアログの上で触れた指。
    fingers: RefCell<HashSet<i64>>,
    screen: Cell<Option<Screen>>,
    is_rearranged: Cell<bool>,
    overlay: RefCell<Option<Picture>>,
    last_pump: Cell<u64>,
}

fn is_same(panel: &Panel, dialog: &Rc<RefCell<Dialog>>) -> bool {
    Rc::ptr_eq(&panel.dialog, dialog)
}

fn current_screen() -> Option<Screen> {
    let engine = engine();
    let bounds = engine.windows.bounds()?;
    Some(((bounds.width(), bounds.height()), engine.platform.display()))
}

fn view_of(dialog: &RefCell<Dialog>, (screen, display): Screen) -> View {
    let is_touch = engine().platform.is_touch_screen();
    dialog.borrow().view(display, screen, is_touch)
}

impl Floating {
    pub fn open(&self, dialog: &Rc<RefCell<Dialog>>, owner: &Object, is_blocking: bool) {
        self.close(dialog);
        dialog.borrow_mut().is_changed = true;
        self.panels.borrow_mut().push(Panel {
            dialog: dialog.clone(),
            owner: owner.downgrade(),
            is_blocking,
        });
        self.is_active.set(true);
    }

    pub fn close(&self, dialog: &Rc<RefCell<Dialog>>) {
        let mut panels = self.panels.borrow_mut();
        let count = panels.len();
        panels.retain(|panel| !is_same(panel, dialog));
        if panels.len() != count {
            self.is_rearranged.set(true);
            for held in [&self.captured, &self.pointed] {
                held.borrow_mut().take_if(|held| Rc::ptr_eq(held, dialog));
            }
        }
    }

    fn is_blocking(&self) -> bool {
        self.panels.borrow().iter().any(|panel| panel.is_blocking)
    }

    /// マウスがダイアログの上にあるかどうか。
    pub fn is_pointed(&self) -> bool {
        self.pointed.borrow().is_some()
    }

    fn dialog_at(&self, screen: Screen, (x, y): (i32, i32)) -> Option<Rc<RefCell<Dialog>>> {
        let panels = self.panels.borrow();
        let mut dialogs = panels.iter().rev().map(|panel| &panel.dialog);
        dialogs
            .find(|dialog| dialog.borrow().covers(&view_of(dialog, screen), x, y))
            .cloned()
    }

    fn raise(&self, dialog: &Rc<RefCell<Dialog>>) {
        let mut panels = self.panels.borrow_mut();
        if let Some(index) = panels.iter().position(|panel| is_same(panel, dialog)) {
            let panel = panels.remove(index);
            panels.push(panel);
            self.is_rearranged.set(true);
        }
    }

    /// ダイアログへの操作なら受け取り、真を返す。
    pub fn receive(&self, input: &Input) -> bool {
        if self.panels.borrow().is_empty() {
            return false;
        }
        let Some(screen) = current_screen() else {
            return false;
        };
        let input = to_display(input.clone(), screen.1);
        let target = match input {
            Input::MouseMove { x, y }
            | Input::Wheel { x, y, .. }
            | Input::MouseDown { x, y, .. }
            | Input::MouseUp { x, y, .. } => {
                let captured = self.captured.borrow().clone();
                let target = captured.or_else(|| self.dialog_at(screen, (x, y)));
                self.point(target.as_ref());
                target
            }
            Input::MouseLeave => {
                self.point(None);
                return false;
            }
            Input::Touch { phase, x, y, id, .. } => return self.touch(screen, phase, (x, y), id),
            Input::KeyDown { .. }
            | Input::KeyUp { .. }
            | Input::KeyPress { .. }
            | Input::Compose { .. }
            | Input::Back => {
                let panels = self.panels.borrow();
                let front = panels.last().filter(|_| self.is_active.get());
                front.map(|panel| panel.dialog.clone())
            }
            _ => return false,
        };
        match input {
            Input::MouseDown { .. } => {
                self.is_active.set(target.is_some());
                target.iter().for_each(|target| self.raise(target));
                self.captured.replace(target.clone());
            }
            Input::MouseUp { .. } => drop(self.captured.take()),
            _ => {}
        }
        let Some(target) = target else {
            return self.is_blocking();
        };
        let view = view_of(&target, screen);
        target
            .borrow_mut()
            .receive(&view, input, engine().platform.is_touch_screen());
        let editing = target.borrow_mut().editing.take();
        if let Some(index) = editing {
            edit(&target, index);
        }
        self.dispatch(&target);
        true
    }

    fn point(&self, target: Option<&Rc<RefCell<Dialog>>>) {
        let previous = self.pointed.replace(target.cloned());
        if let Some(previous) =
            previous.filter(|previous| target.is_none_or(|target| !Rc::ptr_eq(previous, target)))
        {
            let mut dialog = previous.borrow_mut();
            dialog.pointer = None;
            dialog.is_changed = true;
        }
    }

    /// 指の操作はマウスの操作としても届くので、ゲームに伝えないだけでよい。
    fn touch(&self, screen: Screen, phase: Phase, (x, y): (f64, f64), id: i64) -> bool {
        let position = screen.1.position((x as i32, y as i32));
        let mut fingers = self.fingers.borrow_mut();
        match phase {
            Phase::Down if self.is_blocking() || self.dialog_at(screen, position).is_some() => {
                fingers.insert(id)
            }
            Phase::Up => fingers.remove(&id),
            _ => fingers.contains(&id),
        }
    }

    /// 起きたことをスクリプトに伝える。スクリプトは、その中でダイアログを変えたり閉じたりする。
    fn dispatch(&self, dialog: &Rc<RefCell<Dialog>>) {
        let owner = {
            let panels = self.panels.borrow();
            let panel = panels.iter().find(|panel| is_same(panel, dialog));
            panel.and_then(|panel| panel.owner.upgrade())
        };
        loop {
            let event = dialog.borrow_mut().events.pop_front();
            let (Some(owner), Some(event)) = (&owner, event) else {
                return;
            };
            report(owner.call("__receive", &Event::to_arguments(event)), "dialog");
        }
    }

    /// 変わったところがあれば描き直し、真を返す。
    pub fn update(&self) -> bool {
        let is_alive = |panel: &Panel| panel.owner.upgrade().is_some_and(|owner| owner.is_valid());
        let mut panels = self.panels.borrow_mut();
        let count = panels.len();
        panels.retain(is_alive);
        let is_changed = self.is_rearranged.take()
            | (panels.len() != count)
            | panels.iter().fold(false, |is_changed, panel| {
                std::mem::take(&mut panel.dialog.borrow_mut().is_changed) | is_changed
            });
        let screen = current_screen().filter(|_| !panels.is_empty());
        let is_moved = self.screen.replace(screen) != screen;
        if !is_changed && !is_moved {
            return false;
        }
        let pictures = screen.map(|screen| {
            panels
                .iter()
                .map(move |panel| Picture::from(&view_of(&panel.dialog, screen).draw(&panel.dialog.borrow())))
        });
        let stacked = pictures
            .into_iter()
            .flatten()
            .fold(None, |below, above| Picture::stacked(below, Some(above)));
        self.overlay.replace(stacked);
        true
    }

    /// ゲームの画面に重ねる画像。
    pub fn overlay(&self) -> Option<Picture> {
        self.overlay.borrow().clone()
    }

    /// スクリプトの処理が続いている間でも、ダイアログを操作でき、進み具合が見えるようにする。
    pub fn pump(&self) {
        let engine = engine();
        let now = engine.platform.now();
        if self.panels.borrow().is_empty() || now < self.last_pump.get() + PUMP_INTERVAL {
            return;
        }
        for input in engine.platform.wait() {
            if !self.receive(&input) {
                engine.inputs.borrow_mut().push(input);
            }
        }
        engine.windows.refresh_dialogs();
        self.last_pump.set(engine.platform.now());
    }
}

impl Event {
    /// つまみかどうか、通知の番号、部品の番号、つまみの位置。
    pub fn to_arguments(self) -> [Value; 4] {
        match self {
            Self::Command { id, notice } => [false.into(), notice.into(), id.into(), 0.into()],
            Self::Scroll { id, notice, position } => [true.into(), notice.into(), id.into(), position.into()],
        }
    }
}
