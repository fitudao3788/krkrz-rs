//! ウィンドウを開き、入力をゲームに渡し、画像を表示する。

use std::sync::Arc;

use krkrz_core::platform::{
    CursorShape, Display, Enlarging, Frame, Input, MouseButton, Phase, WindowChange, Zoom,
};
use krkrz_graphics::Rect;
use winit::{
    application::ApplicationHandler,
    dpi::{PhysicalPosition, PhysicalSize},
    event::{ElementState, Ime, KeyEvent, MouseScrollDelta, TouchPhase, WindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::{Key, NamedKey, PhysicalKey},
    window::{CursorIcon, Fullscreen, Window, WindowId, WindowLevel},
};

use crate::{
    System,
    bridge::{Message, Shared},
    keyboard::{self, virtual_key},
    placement::Placement,
    pointer,
    touch::Touch,
    view::View,
};

const WHEEL_STEP: f64 = 120.0;
const CONTROL_KEY: u16 = 0x11;
/// 画面の上から、この分の 1 までの範囲で下に動かすと、メニューを開く。
const MENU_EDGE_DIVISOR: i32 = 10;

/// ウィンドウが、いつも画面いっぱいに広がっている。
const IS_ALWAYS_FULL: bool = cfg!(any(target_os = "android", target_os = "ios"));

pub struct App {
    shared: Arc<Shared>,
    system: Arc<dyn System>,
    window: Option<Arc<Window>>,
    view: Option<View>,
    starts_full_screen: bool,
    /// ウィンドウを表示しない。
    is_hidden: bool,
    picture: (usize, usize),
    /// メニューバーの高さ。単位は画面の画素。
    bar: usize,
    /// ウィンドウの大きさに含めたメニューバーの高さ。
    fitted_bar: usize,
    /// ウィンドウに頼んだ、まだ反映されていない大きさ。
    requested: Option<PhysicalSize<u32>>,
    /// 指の操作でメニューを呼び出せる。
    offers_menu: bool,
    enlarging: Enlarging,
    /// 全画面にするように頼まれている。
    is_full_screen: bool,
    /// 最後に表示した画像。画面を作り直したときに使う。
    frame: Option<Frame>,
    cursor: (i32, i32),
    touch: Touch,
    /// 文字を入力している場所。
    text_area: Option<Rect>,
    /// 画面のキーボードが隠している、下端からの高さ。
    covered: u32,
    /// ウィンドウを用意できたときに、ゲームを始める処理。
    start: Option<Box<dyn FnOnce()>>,
    pub drawn: u32,
    pub result: Result<(), String>,
}

impl App {
    pub fn new(
        shared: Arc<Shared>,
        system: Arc<dyn System>,
        starts_full_screen: bool,
        is_hidden: bool,
        start: Box<dyn FnOnce()>,
    ) -> Self {
        Self {
            shared,
            system,
            window: None,
            view: None,
            starts_full_screen,
            is_hidden,
            picture: (1280, 720),
            bar: 0,
            fitted_bar: 0,
            requested: None,
            offers_menu: false,
            enlarging: Enlarging::default(),
            is_full_screen: false,
            frame: None,
            cursor: (0, 0),
            touch: Touch::default(),
            text_area: None,
            covered: 0,
            start: Some(start),
            drawn: 0,
            result: Ok(()),
        }
    }

    fn open(&self, events: &ActiveEventLoop) -> Result<(Arc<Window>, View), String> {
        let attributes = Window::default_attributes()
            .with_title("krkrz-rs")
            .with_inner_size(PhysicalSize::new(self.picture.0 as u32, self.picture.1 as u32))
            .with_visible(false)
            .with_active(!self.is_hidden);
        let window = Arc::new(
            events
                .create_window(attributes)
                .map_err(|error| error.to_string())?,
        );
        let view = View::new(&window)?;
        Ok((window, view))
    }

    fn fail(&mut self, events: &ActiveEventLoop, error: String) {
        self.result = Err(error);
        events.exit();
    }

    /// メニューを画面の細かさで描けるように、ゲームの側に大きさを伝える。
    fn share_display(&self) {
        let placement = self.placement();
        if let Some(window) = self.window.as_ref().filter(|_| placement.scale > 0.0) {
            self.shared.set_display(Display {
                scale: placement.scale,
                density: window.scale_factor(),
                cropped: placement.cropped(self.bar),
            });
        }
    }

    fn draw(&mut self, events: &ActiveEventLoop) {
        self.share_display();
        let placement = self.placement();
        if let (Some(window), Some(view)) = (&self.window, &mut self.view) {
            match view.draw(window, placement, self.enlarging.is_smooth) {
                Ok(is_drawn) => self.drawn += u32::from(is_drawn),
                Err(error) => self.fail(events, error),
            }
        }
    }

    /// 今のウィンドウの状態で使う拡大の方法。
    fn zoom(&self) -> Zoom {
        match &self.window {
            _ if IS_ALWAYS_FULL || self.is_full_screen => self.enlarging.full_screen,
            Some(window) if window.is_maximized() => self.enlarging.maximized,
            _ => Zoom::default(),
        }
    }

    fn placement(&self) -> Placement {
        let size = self
            .window
            .as_ref()
            .map_or(PhysicalSize::default(), |window| window.inner_size());
        let placement = Placement::fit((size.width, size.height), self.picture, self.bar, self.zoom());
        match self.text_area {
            // 入力している行のすぐ下にも、1 行分は見えるようにする。
            Some(area) if self.covered > 0 => placement.raised(
                f64::from(size.height.saturating_sub(self.covered)),
                area.bottom + area.height(),
            ),
            _ => placement,
        }
    }

    fn position(&self, position: PhysicalPosition<f64>) -> (i32, i32) {
        self.placement().to_picture(position.x, position.y)
    }

    /// ゲームの画像の大きさが変わらないように、メニューバーの分だけウィンドウの高さを変える。
    fn fit_bar(&mut self) {
        let (before, bar) = (self.fitted_bar, self.bar);
        let Some(window) = self.window.as_ref().filter(|_| before != bar) else {
            return;
        };
        if window.fullscreen().is_some() || window.is_maximized() {
            return;
        }
        self.fitted_bar = bar;
        let size = self.requested.unwrap_or_else(|| window.inner_size());
        let height = (size.height + bar as u32).saturating_sub(before as u32).max(1);
        self.request_size(PhysicalSize::new(size.width, height));
    }

    fn request_size(&mut self, size: PhysicalSize<u32>) {
        if let Some(window) = &self.window {
            // すぐに変わったときは、大きさが返る。
            self.requested = window.request_inner_size(size).is_none().then_some(size);
        }
    }

    fn change(&mut self, change: WindowChange) {
        let Some(window) = &self.window else { return };
        match change {
            WindowChange::Title(title) => window.set_title(&title),
            WindowChange::InnerSize { width, height } => {
                if window.fullscreen().is_none() {
                    let (width, height) = (width.max(1) as u32, height.max(1) as u32);
                    self.request_size(PhysicalSize::new(width, height + self.fitted_bar as u32));
                }
            }
            WindowChange::FullScreen(is_full_screen) => {
                self.is_full_screen = is_full_screen;
                if !self.is_hidden {
                    window.set_fullscreen(is_full_screen.then_some(Fullscreen::Borderless(None)));
                }
            }
            WindowChange::Maximized(is_maximized) if !self.is_hidden => window.set_maximized(is_maximized),
            WindowChange::Minimized if !self.is_hidden => window.set_minimized(true),
            WindowChange::StaysOnTop(stays_on_top) if !self.is_hidden => {
                window.set_window_level(if stays_on_top {
                    WindowLevel::AlwaysOnTop
                } else {
                    WindowLevel::Normal
                });
            }
            WindowChange::Resizable(is_resizable) if !self.is_hidden => window.set_resizable(is_resizable),
            WindowChange::Enlarging(enlarging) => {
                self.enlarging = enlarging;
                self.share_display();
                window.request_redraw();
            }
            WindowChange::Visible(is_visible) if !self.is_hidden => {
                window.set_visible(is_visible);
                if is_visible && std::mem::take(&mut self.starts_full_screen) {
                    self.is_full_screen = true;
                    window.set_fullscreen(Some(Fullscreen::Borderless(None)));
                }
            }
            WindowChange::OffersMenu(offers_menu) => self.offers_menu = offers_menu,
            WindowChange::Cursor(shape) => {
                window.set_cursor_visible(shape != CursorShape::Hidden);
                window.set_cursor(match shape {
                    CursorShape::Arrow | CursorShape::Hidden => CursorIcon::Default,
                    CursorShape::Hand => CursorIcon::Pointer,
                    CursorShape::Text => CursorIcon::Text,
                    CursorShape::Wait => CursorIcon::Wait,
                    CursorShape::Move => CursorIcon::Move,
                });
            }
            WindowChange::CursorPosition { x, y } if window.has_focus() && !self.is_hidden => {
                let place = self.placement().to_window(x, y);
                // カーソルのない端末でも、パッドで選んだ部品が分かるように、動いたことにする。
                if window
                    .set_cursor_position(PhysicalPosition::new(place.0, place.1))
                    .is_err()
                {
                    self.shared.send(Input::MouseMove { x, y });
                }
            }
            WindowChange::TextInput(area) => {
                let is_started = self.text_area.is_some() != area.is_some();
                self.text_area = area;
                window.request_redraw();
                if is_started && self.system.use_keyboard(area.is_some()) {
                    return;
                }
                window.set_ime_allowed(area.is_some());
                if let Some(area) = area {
                    let placement = self.placement();
                    let (left, top) = placement.to_window(area.left, area.top);
                    let (right, bottom) = placement.to_window(area.right, area.bottom);
                    window.set_ime_cursor_area(
                        PhysicalPosition::new(left, top),
                        PhysicalSize::new(right - left, bottom - top),
                    );
                }
            }
            WindowChange::BeginMove if !self.is_hidden => {
                let _ = window.drag_window();
            }
            // 閉じるのは、ゲームが終わってから。
            _ => {}
        }
    }

    /// ウィンドウの外にあるマウスの位置を調べ直す。
    fn track_pointer(&self) {
        let window = self.window.as_ref().filter(|_| !self.is_hidden);
        if let Some(position) = window.and_then(|window| pointer::position_from(window)) {
            self.shared.set_cursor(self.position(position));
        }
    }

    fn receive_key(&self, event: KeyEvent) {
        let is_down = event.state == ElementState::Pressed;
        if event.logical_key == Key::Named(NamedKey::BrowserBack) {
            // スマートフォンの「戻る」では、ゲームに終わってよいかを尋ねさせる。
            if is_down && !event.repeat {
                self.shared.send(Input::Close);
            }
            return;
        }
        if let PhysicalKey::Code(code) = event.physical_key
            && let Some(key) = virtual_key(code)
        {
            self.shared.set_key(key, is_down);
            self.shared.send(if is_down {
                Input::KeyDown {
                    key,
                    repeat: event.repeat,
                }
            } else {
                Input::KeyUp { key }
            });
        }
        if is_down
            && let Some(text) = event.text
            && !self.shared.is_key_down(CONTROL_KEY)
        {
            self.shared.send(Input::KeyPress {
                text: text.to_string(),
            });
        }
    }

    fn receive_button(&self, state: ElementState, button: winit::event::MouseButton) {
        let (x, y) = self.cursor;
        let (button, key) = match button {
            winit::event::MouseButton::Left => (MouseButton::Left, keyboard::LEFT_BUTTON),
            winit::event::MouseButton::Right => (MouseButton::Right, keyboard::RIGHT_BUTTON),
            winit::event::MouseButton::Middle => (MouseButton::Middle, keyboard::MIDDLE_BUTTON),
            _ => return,
        };
        let is_down = state == ElementState::Pressed;
        self.shared.set_key(key, is_down);
        self.shared.send(if is_down {
            Input::MouseDown { x, y, button }
        } else {
            Input::MouseUp { x, y, button }
        });
    }

    fn receive_touch(&mut self, id: u64, phase: TouchPhase, location: PhysicalPosition<f64>) {
        // キーボードを閉じた後でも、画面に触れればまた出る。
        if phase == TouchPhase::Started && self.text_area.is_some() && self.covered == 0 {
            self.system.use_keyboard(true);
        }
        let position = self.position(location);
        let (x, y) = (f64::from(position.0), f64::from(position.1));
        self.shared.send(Input::Touch {
            phase: match phase {
                TouchPhase::Started => Phase::Down,
                TouchPhase::Moved => Phase::Move,
                TouchPhase::Ended | TouchPhase::Cancelled => Phase::Up,
            },
            x,
            y,
            width: 1.0,
            height: 1.0,
            id: id as i64,
        });
        let menu_edge = self
            .offers_menu
            .then_some(self.picture.1 as i32 / MENU_EDGE_DIVISOR);
        for input in self.touch.receive(id, phase, position, menu_edge) {
            self.shared.send(input);
        }
    }
}

impl ApplicationHandler<Message> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        self.shared.suspend(false);
        if let Some(window) = &self.window {
            if self.view.is_none() {
                match View::new(window) {
                    Ok(mut view) => {
                        self.frame.iter().for_each(|frame| view.upload(frame));
                        self.view = Some(view);
                        self.draw(events);
                    }
                    Err(error) => self.fail(events, error),
                }
            }
            return;
        }
        if let Some(monitor) = events
            .primary_monitor()
            .or_else(|| events.available_monitors().next())
        {
            self.shared
                .set_screen(monitor.size().width, monitor.size().height);
            if let Some(rate) = monitor.refresh_rate_millihertz() {
                self.shared.set_refresh_rate(f64::from(rate) / 1000.0);
            }
        }
        match self.open(events) {
            Ok((window, view)) => {
                self.window = Some(window);
                self.view = Some(view);
                if let Some(start) = self.start.take() {
                    start();
                }
            }
            Err(error) => self.fail(events, error),
        }
    }

    /// スマートフォンでは、隠れている間は画面がなくなる。
    fn suspended(&mut self, _events: &ActiveEventLoop) {
        self.view = None;
        self.shared.release_keys();
        self.shared.suspend(true);
    }

    fn user_event(&mut self, events: &ActiveEventLoop, message: Message) {
        match message {
            Message::Frame => {
                let Some(frame) = self.shared.take_frame() else {
                    return;
                };
                self.picture = (frame.game.width, frame.game.height);
                self.bar = frame.bar.as_ref().map_or(0, |bar| bar.height);
                self.fit_bar();
                if let Some(view) = &mut self.view {
                    view.upload(&frame);
                }
                self.frame = Some(frame);
                self.draw(events);
            }
            Message::Window(change) => self.change(change),
            Message::Touch { id, phase, x, y } => self.receive_touch(id, phase, PhysicalPosition::new(x, y)),
            Message::Cover(height) => {
                self.covered = height;
                self.draw(events);
            }
            Message::Restarted => {
                self.offers_menu = false;
                for change in [
                    WindowChange::FullScreen(false),
                    WindowChange::Maximized(false),
                    WindowChange::StaysOnTop(false),
                    WindowChange::Resizable(true),
                    WindowChange::Enlarging(Enlarging::default()),
                    WindowChange::Cursor(CursorShape::Arrow),
                    WindowChange::TextInput(None),
                ] {
                    self.change(change);
                }
            }
            Message::Finished(result) => {
                self.result = result;
                events.exit();
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _window: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.track_pointer();
                self.shared.send(Input::Close);
            }
            WindowEvent::RedrawRequested => self.draw(events),
            WindowEvent::Resized(_) => {
                self.requested = None;
                self.share_display();
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::Focused(is_active) => {
                if !is_active {
                    self.shared.release_keys();
                }
                self.shared.send(Input::Activate(is_active));
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (x, mut y) = self.position(position);
                // 全画面で上に余白があっても、上端に触れるとメニューが出るようにする。
                if position.y < 1.0
                    && self
                        .window
                        .as_ref()
                        .is_some_and(|window| window.fullscreen().is_some())
                {
                    y = 0;
                }
                self.cursor = (x, y);
                self.shared.send(Input::MouseMove { x, y });
            }
            WindowEvent::CursorLeft { .. } => {
                self.track_pointer();
                self.shared.send(Input::MouseLeave);
            }
            WindowEvent::MouseInput { state, button, .. } => self.receive_button(state, button),
            WindowEvent::MouseWheel { delta, .. } => {
                let delta = match delta {
                    MouseScrollDelta::LineDelta(_, lines) => f64::from(lines) * WHEEL_STEP,
                    MouseScrollDelta::PixelDelta(distance) => distance.y,
                };
                let (x, y) = self.cursor;
                self.shared.send(Input::Wheel {
                    x,
                    y,
                    delta: delta as i32,
                });
            }
            WindowEvent::Touch(touch) => self.receive_touch(touch.id, touch.phase, touch.location),
            WindowEvent::DroppedFile(path) => self.shared.send(Input::FileDrop(vec![path])),
            WindowEvent::Ime(Ime::Preedit(text, _)) => self.shared.send(Input::Compose { text }),
            WindowEvent::Ime(Ime::Commit(text)) => self.shared.send(Input::KeyPress { text }),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => self.receive_key(event),
            _ => {}
        }
    }
}
