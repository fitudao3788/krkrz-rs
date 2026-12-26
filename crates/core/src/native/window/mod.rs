//! ウィンドウの状態と、操作をイベントにして届ける処理。

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

use krkrz_graphics::Bitmap;
use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value, WeakObject, set_argument};

mod desktop;
mod menu_bar;
mod mouse_key;
mod script;
mod touch;

pub use desktop::{Front, Windows};
pub use script::register;

use menu_bar::MenuBar;
use mouse_key::MouseKey;
pub use touch::Phase;
use touch::{Gesture, Touches, Velocity};

use super::layer::{Layer, Manager, TreeOwner};
use crate::{
    engine::engine,
    events::{Priority, event_object, report},
    menu::shortcut_name,
    platform::{CursorShape, Input, MouseButton, WindowChange},
};

/// `ssShift` など、修飾キーとボタンの状態を表す値。
mod shift {
    pub const SHIFT: i64 = 0x01;
    pub const ALT: i64 = 0x02;
    pub const CTRL: i64 = 0x04;
    pub const LEFT: i64 = 0x08;
    pub const RIGHT: i64 = 0x10;
    pub const MIDDLE: i64 = 0x20;
    pub const DOUBLE: i64 = 0x40;
    pub const REPEAT: i64 = 0x80;
}

const MODIFIER_KEYS: [(u16, i64); 3] = [(0x10, shift::SHIFT), (0x12, shift::ALT), (0x11, shift::CTRL)];
const DEFAULT_HINT_DELAY: i64 = 500;
const DOUBLE_CLICK_MILLISECONDS: u64 = 500;
const DOUBLE_CLICK_DISTANCE: i32 = 4;

/// カーソルの表示のしかた。`mouseCursorState` の値。
const CURSOR_HIDDEN_TEMPORARILY: i64 = 1;
const CURSOR_HIDDEN: i64 = 2;

/// 画面の上でのウィンドウの広がり。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Extent {
    #[default]
    Normal,
    Maximized,
    FullScreen,
}

pub struct Window {
    myself: Weak<Window>,
    object: RefCell<WeakObject>,
    managers: RefCell<Vec<Rc<Manager>>>,
    screen: RefCell<Bitmap>,
    /// ウィンドウと一緒に無効化するオブジェクト。
    objects: RefCell<Vec<Value>>,
    draw_device: RefCell<Value>,
    caption: RefCell<String>,
    inner_size: Cell<(i32, i32)>,
    zoom: Cell<(i32, i32)>,
    is_visible: Cell<bool>,
    is_modal: Cell<bool>,
    is_full_screen: Cell<bool>,
    is_maximized: Cell<bool>,
    extent: Cell<Extent>,
    touches: RefCell<Touches>,
    mouse_velocity: RefCell<Velocity>,
    mouse_key: MouseKey,
    /// マウスが乗っているレイヤーの説明と、知らせる時刻。
    hint: RefCell<(String, Option<u64>)>,
    cursor_state: Cell<i64>,
    cursor: Cell<i64>,
    /// 直前に押した時刻と位置。ダブルクリックを見分ける。
    last_press: Cell<(u64, i32, i32)>,
    can_close: Cell<bool>,
    /// 動作に影響しない設定。
    values: RefCell<HashMap<&'static str, Value>>,
}

fn modifiers() -> i64 {
    let engine = engine();
    MODIFIER_KEYS
        .iter()
        .filter(|(key, _)| engine.is_key_down(*key))
        .map(|(_, flag)| flag)
        .sum()
}

impl Native for Window {
    fn invalidate(&self) {
        let engine = engine();
        let is_main = self.is_main();
        engine.windows.remove(self);
        if let Some(object) = self.owner() {
            engine.events.cancel(&object);
        }
        for value in self.objects.take() {
            if let Some(object) = value.as_object().filter(|object| object.is_valid()) {
                report(object.invalidate().map(Value::from), "Window.invalidate");
            }
        }
        self.is_modal.set(false);
        self.managers.take();
        self.draw_device.take();
        if is_main {
            engine.platform.change_window(WindowChange::Closed);
            engine.terminate();
        }
    }
}

impl Window {
    fn new() -> Rc<Self> {
        Rc::new_cyclic(|myself| Self {
            myself: myself.clone(),
            object: RefCell::default(),
            managers: RefCell::default(),
            screen: RefCell::new(Bitmap::new(0, 0, 0)),
            objects: RefCell::default(),
            draw_device: RefCell::default(),
            caption: RefCell::default(),
            inner_size: Cell::new((640, 480)),
            zoom: Cell::new((1, 1)),
            is_visible: Cell::new(false),
            is_modal: Cell::new(false),
            is_full_screen: Cell::new(false),
            is_maximized: Cell::new(false),
            extent: Cell::default(),
            touches: RefCell::default(),
            mouse_velocity: RefCell::default(),
            mouse_key: MouseKey::default(),
            hint: RefCell::default(),
            cursor_state: Cell::new(0),
            cursor: Cell::new(0),
            last_press: Cell::default(),
            can_close: Cell::new(false),
            values: RefCell::default(),
        })
    }

    pub fn owner(&self) -> Option<Object> {
        self.object.borrow().upgrade()
    }

    pub fn is_main(&self) -> bool {
        engine()
            .windows
            .main()
            .is_some_and(|main| std::ptr::eq(&*main, self))
    }

    /// 新しいレイヤーの木を表示する。
    pub fn add_manager(&self) -> Rc<Manager> {
        let manager = Manager::new(self.myself.clone());
        self.managers.borrow_mut().push(manager.clone());
        manager
    }

    fn managers(&self) -> Vec<Rc<Manager>> {
        self.managers.borrow().clone()
    }

    /// 奥から手前の順に並べた、すべてのレイヤー。
    pub fn layers(&self) -> Vec<Rc<Layer>> {
        self.managers()
            .iter()
            .flat_map(|manager| manager.nodes())
            .collect()
    }

    /// 表示中のレイヤーの一覧。調査用。
    pub fn describe_layers(&self) -> String {
        let mut output = String::new();
        for layer in self.managers().iter().filter_map(|manager| manager.primary()) {
            layer.describe(0, &mut output);
        }
        output
    }

    pub fn screen(&self) -> Bitmap {
        self.screen.borrow().clone()
    }

    /// `fullScreen` のほか、枠をなくして最大化したときも、画面全体に広げる。
    fn update_extent(&self) {
        let is_covering = self.is_maximized.get() && !self.has_frame();
        let extent = if self.is_full_screen.get() || is_covering {
            Extent::FullScreen
        } else if self.is_maximized.get() {
            Extent::Maximized
        } else {
            Extent::Normal
        };
        let before = self.extent.replace(extent);
        if before == extent {
            return;
        }
        match before {
            Extent::FullScreen => self.change(WindowChange::FullScreen(false)),
            Extent::Maximized => self.change(WindowChange::Maximized(false)),
            Extent::Normal => {}
        }
        match extent {
            Extent::FullScreen => self.change(WindowChange::FullScreen(true)),
            Extent::Maximized => self.change(WindowChange::Maximized(true)),
            Extent::Normal => {}
        }
    }

    pub(crate) fn change(&self, change: WindowChange) {
        if self.is_main() {
            engine().platform.change_window(change);
        }
    }

    fn fire(&self, event: &'static str, args: &[Value]) -> Result<()> {
        self.owner()
            .map_or(Ok(()), |owner| owner.call(event, args).map(drop))
    }

    fn for_managers(&self, operation: impl Fn(&Manager) -> Result<()>) -> Result<()> {
        self.managers().iter().try_for_each(|manager| operation(manager))
    }

    /// レイヤーの変わった部分を描く。描いたら真を返す。
    fn update_screen(&self) -> bool {
        let mut screen = self.screen.replace(Bitmap::new(0, 0, 0));
        let is_changed = self
            .managers()
            .iter()
            .fold(false, |changed, manager| manager.draw(&mut screen) | changed);
        self.screen.replace(screen);
        is_changed
    }

    fn recheck_mouse(&self) {
        report(
            self.for_managers(Manager::recheck_mouse).map(|()| Value::Void),
            "mouse",
        );
    }

    fn number(&self, name: &'static str) -> i32 {
        self.values
            .borrow()
            .get(name)
            .and_then(|value| value.int().ok())
            .unwrap_or(0) as i32
    }

    fn flag(&self, name: &'static str) -> bool {
        self.number(name) != 0
    }

    fn set_number(&self, name: &'static str, value: i32) {
        self.values.borrow_mut().insert(name, value.into());
    }

    fn position(&self) -> (i32, i32) {
        (self.number("left"), self.number("top"))
    }

    fn layer_position(&self) -> (i32, i32) {
        (self.number("layerLeft"), self.number("layerTop"))
    }

    fn set_position(&self, left: i32, top: i32) {
        self.set_number("left", left);
        self.set_number("top", top);
        engine().windows.rearrange();
    }

    fn has_frame(&self) -> bool {
        const NO_BORDER: i64 = 0;
        self.values
            .borrow()
            .get("borderStyle")
            .and_then(|value| value.int().ok())
            != Some(NO_BORDER)
    }

    fn cursor_shape(&self) -> CursorShape {
        if self.cursor_state.get() != 0 {
            return CursorShape::Hidden;
        }
        match self.cursor.get() {
            -1 => CursorShape::Hidden,
            -4 => CursorShape::Text,
            -11 | -17 => CursorShape::Wait,
            -21 => CursorShape::Hand,
            -5 | -22 => CursorShape::Move,
            _ => CursorShape::Arrow,
        }
    }

    fn set_cursor_state(&self, state: i64) {
        if self.cursor_state.replace(state) != state {
            self.show_cursor();
        }
    }

    fn show_cursor(&self) {
        let engine = engine();
        if engine.windows.owns_cursor(self) {
            engine
                .platform
                .change_window(WindowChange::Cursor(self.cursor_shape()));
        }
    }

    /// 時刻が来たら、マウスが乗っているレイヤーの説明を知らせる。
    fn advance_hint(&self, now: u64) {
        let is_due = self.hint.borrow().1.is_some_and(|time| time <= now);
        if is_due {
            self.hint.borrow_mut().1 = None;
            self.tell_hint();
        }
    }

    fn tell_hint(&self) {
        let text = self.hint.borrow().0.clone();
        let (x, y) = self
            .managers()
            .first()
            .map(|manager| manager.mouse())
            .unwrap_or_default();
        let args = [
            text.as_str().into(),
            x.into(),
            y.into(),
            i64::from(!text.is_empty()).into(),
        ];
        match self.fire("onHintChanged", &args) {
            Err(Error::MemberNotFound) => {}
            result => report(result.map(|()| Value::Void), "onHintChanged"),
        }
    }

    fn touch(&self, phase: Phase, (x, y): (f64, f64), (width, height): (f64, f64), id: i64) -> Result<()> {
        if !self.flag("enableTouch") {
            return Ok(());
        }
        let gestures = self
            .touches
            .borrow_mut()
            .receive(phase, (x, y), id, engine().platform.now());
        for gesture in gestures {
            let (event, args) = match gesture {
                Gesture::Multi => ("onMultiTouch", Vec::new()),
                Gesture::Scale {
                    start,
                    current,
                    center: (x, y),
                    is_first,
                } => (
                    "onTouchScaling",
                    vec![
                        start.into(),
                        current.into(),
                        x.into(),
                        y.into(),
                        i64::from(is_first).into(),
                    ],
                ),
                Gesture::Rotate {
                    start,
                    current,
                    distance,
                    center: (x, y),
                    is_first,
                } => {
                    let flag = i64::from(is_first).into();
                    (
                        "onTouchRotate",
                        vec![
                            start.into(),
                            current.into(),
                            distance.into(),
                            x.into(),
                            y.into(),
                            flag,
                        ],
                    )
                }
            };
            self.fire(event, &args)?;
            self.for_managers(|manager| manager.gesture(event, &args))?;
        }
        let event = match phase {
            Phase::Down => "onTouchDown",
            Phase::Move => "onTouchMove",
            Phase::Up => "onTouchUp",
        };
        self.fire(
            event,
            &[x.into(), y.into(), width.into(), height.into(), id.into()],
        )?;
        self.for_managers(|manager| manager.touch(event, (x, y), (width, height), id))
    }

    fn receive(&self, input: Input, buttons: &Cell<i64>) -> Result<()> {
        let flag = |button| match button {
            MouseButton::Left => (0, shift::LEFT),
            MouseButton::Right => (1, shift::RIGHT),
            MouseButton::Middle => (2, shift::MIDDLE),
        };
        match input {
            Input::MouseMove { x, y } => {
                if self.cursor_state.get() == CURSOR_HIDDEN_TEMPORARILY {
                    self.set_cursor_state(0);
                }
                self.mouse_velocity
                    .borrow_mut()
                    .add(engine().platform.now(), (x.into(), y.into()));
                let shift = modifiers() | buttons.get();
                self.fire("onMouseMove", &[x.into(), y.into(), shift.into()])?;
                self.for_managers(|manager| manager.mouse_move(x, y, shift))
            }
            Input::MouseDown { x, y, button } => {
                let (number, flag) = flag(button);
                buttons.set(buttons.get() | flag);
                let now = engine().platform.now();
                let (time, last_x, last_y) = self.last_press.get();
                let is_double = flag == shift::LEFT
                    && time != 0
                    && now - time <= DOUBLE_CLICK_MILLISECONDS
                    && (x - last_x).abs().max((y - last_y).abs()) <= DOUBLE_CLICK_DISTANCE;
                self.last_press.set(if flag == shift::LEFT && !is_double {
                    (now, x, y)
                } else {
                    (0, 0, 0)
                });
                if is_double {
                    self.fire("onDoubleClick", &[x.into(), y.into()])?;
                    self.for_managers(|manager| manager.double_click(x, y))?;
                }
                let shift = modifiers() | buttons.get() | if is_double { shift::DOUBLE } else { 0 };
                self.fire("onMouseDown", &[x.into(), y.into(), number.into(), shift.into()])?;
                self.for_managers(|manager| manager.mouse_down(x, y, number, shift))
            }
            Input::MouseUp { x, y, button } => {
                let (number, flag) = flag(button);
                if flag == shift::LEFT {
                    self.fire("onClick", &[x.into(), y.into()])?;
                    self.for_managers(|manager| manager.click(x, y))?;
                }
                buttons.set(buttons.get() & !flag);
                let shift = modifiers() | buttons.get();
                self.fire("onMouseUp", &[x.into(), y.into(), number.into(), shift.into()])?;
                self.for_managers(|manager| manager.mouse_up(x, y, number, shift))
            }
            Input::MouseLeave => {
                self.for_managers(Manager::mouse_leave)?;
                self.fire("onMouseLeave", &[])
            }
            Input::Wheel { x, y, delta } => {
                let shift = modifiers() | buttons.get();
                self.fire("onMouseWheel", &[shift.into(), delta.into(), x.into(), y.into()])?;
                self.for_managers(|manager| manager.wheel(shift, delta, x, y))
            }
            Input::KeyDown { key, repeat } => self.key(
                "onKeyDown",
                key.into(),
                modifiers() | if repeat { shift::REPEAT } else { 0 },
            ),
            Input::KeyUp { key } => self.key("onKeyUp", key.into(), modifiers()),
            Input::KeyPress { text } => text.chars().try_for_each(|character| {
                let text = character.to_string();
                self.fire("onKeyPress", &[text.as_str().into()])?;
                self.for_managers(|manager| manager.key_press(&text))
            }),
            Input::Compose { .. } | Input::OpenMenu | Input::Suspend => Ok(()),
            Input::Activate(is_active) => {
                self.fire(if is_active { "onActivate" } else { "onDeactivate" }, &[])
            }
            Input::Resize { width, height } => {
                self.inner_size.set((width, height));
                self.fire("onResize", &[])
            }
            Input::Touch {
                phase,
                x,
                y,
                width,
                height,
                id,
            } => self.touch(phase, (x, y), (width, height), id),
            Input::FileDrop(paths) => {
                let names = paths
                    .iter()
                    .map(|path| engine().storage.borrow_mut().grant(path).as_str().into())
                    .collect();
                self.fire("onFileDrop", &[Object::array(names).into()])
            }
            Input::Close | Input::Back => self.close(),
        }
    }

    /// スクリプトが作ったメニュー。
    /// スクリプトで定義されている場合だけ、`event` を呼ぶ。
    fn tell_script(&self, event: &'static str, args: &[Value]) -> Result<()> {
        let is_defined = self
            .owner()
            .is_some_and(|owner| owner.get(event).is_ok_and(|member| member.as_object().is_some()));
        if is_defined {
            self.fire(event, args)
        } else {
            Ok(())
        }
    }

    /// スクリプトの変数が真かどうか。なければ偽。
    fn flag_of_script(&self, name: &str) -> bool {
        self.owner()
            .is_some_and(|owner| owner.get(name).is_ok_and(|value| value.truthy()))
    }

    fn menu(&self) -> Option<Object> {
        let menu = self.owner()?.slot(&"__rootMenu".into())?;
        menu.as_object().filter(|menu| menu.is_valid()).cloned()
    }

    /// メニューを開くキーか、項目のショートカットなら、その処理をして真を返す。
    fn press_menu(&self, key: u16) -> Result<bool> {
        const OPEN_KEY: u16 = 0x79;
        let Some(menu) = self.menu() else { return Ok(false) };
        let flags = modifiers();
        let has = |flag: i64| flags & flag != 0;
        let Some(name) = shortcut_name(key, has(shift::CTRL), has(shift::ALT), has(shift::SHIFT)) else {
            return Ok(false);
        };
        if menu.call("_press", &[name.as_str().into()])?.truthy() {
            return Ok(true);
        }
        let menu_bar = &engine().windows.menu_bar;
        let index = menu_bar
            .find(key)
            .filter(|_| flags == shift::ALT && self.is_main());
        let has_items = menu
            .slot(&"_children".into())
            .and_then(|items| items.as_object()?.items().map(|items| !items.borrow().is_empty()));
        let is_open_key = key == OPEN_KEY && flags == 0 && has_items == Some(true);
        if index.is_none() && !is_open_key {
            return Ok(false);
        }
        menu_bar.open(self, index)?;
        Ok(true)
    }

    fn key(&self, event: &'static str, key: i64, shift: i64) -> Result<()> {
        self.fire(event, &[key.into(), shift.into()])?;
        self.for_managers(|manager| manager.key(event, key, shift))
    }

    fn close(&self) -> Result<()> {
        self.can_close.set(false);
        self.fire("onCloseQuery", &[true.into()])?;
        if !self.can_close.get() {
            return Ok(());
        }
        if self.is_modal.replace(false) {
            self.set_visible(false);
            return Ok(());
        }
        self.owner().map_or(Ok(()), |owner| owner.invalidate().map(drop))
    }

    fn show_modal(&self) {
        self.is_modal.set(true);
        self.set_visible(true);
        let engine = engine();
        while self.is_modal.get() && !engine.is_terminating() {
            engine.step();
        }
    }

    fn set_visible(&self, is_visible: bool) {
        if self.is_visible.replace(is_visible) != is_visible {
            self.change(WindowChange::Visible(is_visible));
            let windows = &engine().windows;
            windows.rearrange();
            if let Some(window) = self.myself.upgrade().filter(|_| is_visible && !self.is_main()) {
                windows.bring_to_front(&window);
                windows.activate(&window);
            }
        }
        if !is_visible {
            self.is_modal.set(false);
        }
    }

    fn set_inner_size(&self, width: i32, height: i32) {
        if self.inner_size.replace((width, height)) != (width, height) {
            self.change(WindowChange::InnerSize { width, height });
            engine().windows.rearrange();
            if let Some(owner) = self.owner() {
                engine()
                    .events
                    .post(&owner, "onResize", Vec::new(), Priority::Normal);
            }
        }
    }

    fn post_input(&self, event: &str, parameters: &Value) -> Result<()> {
        let parameter = |name: &str| parameters.object()?.get(name);
        let input = match event {
            "onKeyDown" => {
                let is_repeat = parameter("shift")?.int()? & shift::REPEAT != 0;
                Input::KeyDown {
                    key: parameter("key")?.int()? as u16,
                    repeat: is_repeat,
                }
            }
            "onKeyUp" => Input::KeyUp {
                key: parameter("key")?.int()? as u16,
            },
            "onKeyPress" => {
                let code = parameter("key")?.int()? as u32;
                Input::KeyPress {
                    text: char::from_u32(code).unwrap_or_default().to_string(),
                }
            }
            _ => return Err(Error::message(format!("イベント {event} には対応していません"))),
        };
        engine().inputs.borrow_mut().push(input);
        Ok(())
    }
}

impl TreeOwner for Window {
    fn owner(&self) -> Option<Object> {
        Window::owner(self)
    }

    fn set_cursor(&self, cursor: i64) {
        self.cursor.set(cursor);
        self.show_cursor();
    }

    fn set_cursor_position(&self, x: i32, y: i32) {
        if let Some(window) = self.myself.upgrade() {
            engine().windows.set_cursor_position(&window, (x, y));
        }
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        self.myself
            .upgrade()
            .map(|window| engine().windows.cursor_in(&window))
    }

    fn set_hint(&self, text: &str) {
        let delay = self
            .values
            .borrow()
            .get("hintDelay")
            .map_or(Ok(DEFAULT_HINT_DELAY), Value::int)
            .unwrap_or(0);
        if self.hint.borrow().0 == text {
            return;
        }
        let had_hint = !self.hint.borrow().0.is_empty();
        self.hint.replace((String::new(), None));
        if had_hint {
            self.tell_hint();
        }
        let time = (!text.is_empty() && delay >= 0).then(|| engine().platform.now() + delay as u64);
        self.hint.replace((text.into(), time));
    }
}
