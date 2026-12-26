//! 開いているウィンドウの重なりと、入力の振り分け。
//!
//! 機種の側のウィンドウは 1 つだけで、メインウィンドウを表示する。ほかのウィンドウは、その画像の上に枠を付けて描く。

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use krkrz_graphics::{Bitmap, Blend, Method, Rect};
use krkrz_tjs2::Value;

use super::{MenuBar, Window, mouse_key};
use crate::{
    engine::engine,
    events::report,
    platform::{CursorShape, Frame, Input, MouseButton, Picture, WindowChange},
    text_box::{centered_top, draw_text, label_font},
};

const BORDER_COLOR: u32 = 0xff70_7070;
const CAPTION_COLOR: u32 = 0xffe8_e8e8;
const CAPTION_TEXT: u32 = 0xff20_2020;
const CAPTION_HEIGHT: i32 = 28;
const BASE_HEIGHT: i32 = 720;

/// マウスがタイトルバーとメニューバーの上にあることを、`windowEx.dll` のイベントで伝える値。
const HIT_CAPTION: i64 = 2;
const HIT_MENU: i64 = 5;
/// タイトルバーから入ってきたとみなす、画像の上端からの距離。
const ENTRANCE_HEIGHT: i32 = 26;

/// 開いているウィンドウ。最初のものがメインウィンドウ。
/// `windowEx.dll` の追加のイベントを使うウィンドウが、真にするメンバー。
const EXTRA_EVENTS_FLAG: &str = "__sendsExtraEvents";

/// ゲームの手前に開いていて、操作を代わりに受け取るもの。
pub enum Front {
    Menu {
        /// 画面の外に置くバー。`None` なら、ふだんのバーのまま。
        bar: Option<Picture>,
        overlay: Option<Picture>,
    },
    Dialog(Picture),
    /// ゲームの画像と同じ大きさの絵のうち、`area` の部分を見せる。
    TextBox {
        picture: Bitmap,
        area: Rect,
    },
}

/// 動かしているウィンドウと、直前のマウスの位置。
type Moving = (Weak<Window>, (i32, i32));

#[derive(Default)]
pub struct Windows {
    windows: RefCell<Vec<Weak<Window>>>,
    /// 押されているマウスのボタン。
    buttons: Cell<i64>,
    /// キーの操作を受け取るウィンドウ。
    active: RefCell<Weak<Window>>,
    hovered: RefCell<Weak<Window>>,
    /// ボタンを押したウィンドウ。離すまで、外に出ても操作を受け取る。
    captured: RefCell<Weak<Window>>,
    /// タイトルバーをつかんで動かしているウィンドウと、直前のマウスの位置。
    moving: RefCell<Option<Moving>>,
    text_input: Cell<Option<Rect>>,
    pub menu_bar: MenuBar,
    front: RefCell<Option<Front>>,
    /// マウスの位置。ウィンドウの外にあれば `None`。
    pointer: Cell<Option<(i32, i32)>>,
    /// メニューの操作に使ったキーの文字を、ゲームに渡さない。
    skips_text: Cell<bool>,
    needs_present: Cell<bool>,
    /// 画面の代わりに見せる画像。
    cover: RefCell<Option<Bitmap>>,
    is_program_active: Cell<bool>,
    is_portrait: Cell<Option<bool>>,
}

/// メインウィンドウの画像の上での、ウィンドウの場所。
struct Placement {
    outer: Rect,
    caption: Option<Rect>,
    close: Rect,
    content: Rect,
    /// 画像を拡大する割合。
    scale: f64,
}

impl Placement {
    fn new(window: &Window, main: &Window, bounds: Rect) -> Self {
        let ratio = |(numerator, denominator): (i32, i32)| {
            f64::from(numerator.max(1)) / f64::from(denominator.max(1))
        };
        let main_zoom = ratio(main.zoom.get());
        let from_main = |length: i32| (f64::from(length) / main_zoom).round() as i32;
        let (width, height) = window.inner_size.get();
        let (width, height) = (from_main(width), from_main(height));
        let has_frame = window.has_frame();
        let border = i32::from(has_frame);
        let caption_height = if has_frame {
            CAPTION_HEIGHT * bounds.height().max(BASE_HEIGHT) / BASE_HEIGHT
        } else {
            0
        };
        let ((left, top), (main_left, main_top)) = (window.position(), main.position());
        let (outer_width, outer_height) = (width + border * 2, height + caption_height + border);
        // つかめなくならないように、画面の中に収める。
        let inside = |position: i32, length: i32, limit: i32| position.min(limit - length).max(0);
        let left = inside(from_main(left - main_left), outer_width, bounds.width());
        let top = inside(from_main(top - main_top), outer_height, bounds.height());
        let caption = Rect::new(left + border, top + border, width, caption_height - border);
        Self {
            outer: Rect::new(left, top, outer_width, outer_height),
            caption: has_frame.then_some(caption),
            close: Rect::new(
                caption.right - caption_height,
                caption.top,
                caption_height,
                caption.height(),
            ),
            content: Rect::new(left + border, top + caption_height, width, height),
            scale: ratio(window.zoom.get()) / main_zoom,
        }
    }

    /// 画面の位置を、ウィンドウの中のレイヤーの位置にする。
    fn to_layer(&self, window: &Window, (x, y): (i32, i32)) -> (i32, i32) {
        let (left, top) = window.layer_position();
        let scaled = |distance: i32| (f64::from(distance) / self.scale).floor() as i32;
        (
            scaled(x - self.content.left) - left,
            scaled(y - self.content.top) - top,
        )
    }

    fn to_screen(&self, window: &Window, (x, y): (i32, i32)) -> (i32, i32) {
        let (left, top) = window.layer_position();
        let scaled = |distance: i32| (f64::from(distance) * self.scale) as i32;
        (
            scaled(x + left) + self.content.left,
            scaled(y + top) + self.content.top,
        )
    }

    fn draw(&self, window: &Window, target: &mut Bitmap) {
        let bounds = target.bounds();
        if let Some(caption) = self.caption {
            target.fill(self.outer.intersect(&bounds), BORDER_COLOR);
            target.fill(caption.intersect(&bounds), CAPTION_COLOR);
            let font = label_font(caption.height() * 6 / 10);
            let mut label = |text: &str, left: i32, clip: Rect| {
                let text: Vec<u16> = text.encode_utf16().collect();
                let top = centered_top(&font, caption);
                draw_text(
                    target,
                    &font,
                    clip.intersect(&bounds),
                    (left, top),
                    &text,
                    CAPTION_TEXT,
                );
            };
            let title = Rect::new(
                caption.left,
                caption.top,
                caption.width() - self.close.width(),
                caption.height(),
            );
            label(
                &window.caption.borrow(),
                caption.left + caption.height() / 3,
                title,
            );
            label("×", self.close.left + self.close.width() / 3, self.close);
        }
        let content = self.content.intersect(&bounds);
        target.fill(content, 0xff00_0000);
        let screen = window.screen();
        let (left, top) = self.to_screen(window, (0, 0));
        let scaled = |length: i32| (f64::from(length) * self.scale) as i32;
        let area = Rect::new(left, top, scaled(screen.width()), scaled(screen.height()));
        target.draw_stretched(
            content,
            area,
            &screen,
            screen.bounds(),
            Blend::new(Method::Copy, 255, false),
            2,
            0.0,
        );
    }
}

fn darken(picture: &mut Bitmap) {
    for pixel in picture.pixels_mut() {
        *pixel = 0xff00_0000 | *pixel >> 1 & 0x007f_7f7f;
    }
}

fn is_same(window: &Rc<Window>, other: &RefCell<Weak<Window>>) -> bool {
    std::ptr::eq(other.borrow().as_ptr(), Rc::as_ptr(window))
}

/// KAG は、終わるときにだけシステム変数を保存する。裏に回っている間に OS が終わらせても、失わないようにする。
fn save_system_variables() -> krkrz_tjs2::Result<()> {
    const SAVE: &str = "saveSystemVariables";
    let kag = krkrz_tjs2::global().get("kag").ok();
    let Some(kag) = kag.as_ref().and_then(Value::as_object) else {
        return Ok(());
    };
    if kag.get(SAVE).is_ok_and(|function| function.as_object().is_some()) {
        kag.call(SAVE, &[])?;
    }
    Ok(())
}

impl Windows {
    pub fn all(&self) -> Vec<Rc<Window>> {
        self.windows.borrow().iter().filter_map(Weak::upgrade).collect()
    }

    pub fn main(&self) -> Option<Rc<Window>> {
        self.windows.borrow().first()?.upgrade()
    }

    pub(super) fn add(&self, window: &Rc<Window>) {
        self.windows.borrow_mut().push(Rc::downgrade(window));
    }

    pub(super) fn remove(&self, window: &Window) {
        self.windows
            .borrow_mut()
            .retain(|known| !std::ptr::eq(known.as_ptr(), window));
        self.needs_present.set(true);
    }

    /// 重なりや位置が変わったので、画面を描き直す。
    pub(super) fn rearrange(&self) {
        self.needs_present.set(true);
    }

    pub fn buttons(&self) -> i64 {
        self.buttons.get()
    }

    /// メインウィンドウの上に表示するウィンドウ。奥から手前の順。
    fn shown(&self) -> Vec<Rc<Window>> {
        let mut windows: Vec<_> = self
            .all()
            .into_iter()
            .skip(1)
            .filter(|window| window.is_visible.get())
            .collect();
        windows.sort_by_key(|window| (window.is_modal.get(), window.flag("stayOnTop")));
        windows
    }

    pub(super) fn bring_to_front(&self, window: &Rc<Window>) {
        let mut windows = self.windows.borrow_mut();
        let position = windows
            .iter()
            .position(|known| std::ptr::eq(known.as_ptr(), Rc::as_ptr(window)));
        if let Some(position) = position.filter(|&position| position > 0) {
            let window = windows.remove(position);
            windows.push(window);
            self.needs_present.set(true);
        }
    }

    fn modal(&self) -> Option<Rc<Window>> {
        self.all().into_iter().rev().find(|window| window.is_modal.get())
    }

    /// キーの操作を受け取るウィンドウ。
    fn key_target(&self) -> Option<Rc<Window>> {
        let modal = self.modal();
        if modal.is_some() {
            return modal;
        }
        let active = self
            .active
            .borrow()
            .upgrade()
            .filter(|window| window.is_visible.get())
            .or_else(|| self.main());
        let trapper = self
            .all()
            .into_iter()
            .rev()
            .find(|window| window.is_visible.get() && window.flag("trapKey"));
        trapper.or(active)
    }

    pub(super) fn activate(&self, window: &Rc<Window>) {
        let previous = self.active.borrow().upgrade().or_else(|| self.main());
        if previous
            .as_ref()
            .is_some_and(|previous| Rc::ptr_eq(previous, window))
        {
            return;
        }
        self.active.replace(Rc::downgrade(window));
        for (window, event) in previous
            .iter()
            .map(|window| (window, "onDeactivate"))
            .chain([(window, "onActivate")])
        {
            report(window.fire(event, &[]).map(|()| Value::Void), event);
        }
    }

    /// ゲームの画像の広がり。
    pub fn bounds(&self) -> Option<Rect> {
        let main = self.main()?;
        let bounds = main.screen.borrow().bounds();
        let (width, height) = main.inner_size.get();
        Some(if bounds.is_empty() {
            Rect::new(0, 0, width, height)
        } else {
            bounds
        })
    }

    /// メインウィンドウ以外の場所。
    fn placement(&self, window: &Rc<Window>) -> Option<Placement> {
        let main = self.main().filter(|main| !Rc::ptr_eq(main, window))?;
        Some(Placement::new(window, &main, self.bounds()?))
    }

    /// `position` にあるウィンドウ。モーダルなウィンドウがあれば、ほかのものは返さない。
    fn window_at(&self, (x, y): (i32, i32)) -> Option<Rc<Window>> {
        let is_hit = |window: &Rc<Window>| {
            self.placement(window)
                .is_none_or(|placement| placement.outer.contains(x, y))
        };
        match self.modal() {
            Some(modal) => Some(modal).filter(is_hit),
            None => self
                .shown()
                .into_iter()
                .rev()
                .find(is_hit)
                .or_else(|| self.main()),
        }
    }

    /// ウィンドウが操作の対象になったり外れたりしたことを、イベントが止まっていても、すぐに知らせる。
    pub fn notice_activation(&self, inputs: &[Input]) {
        for input in inputs {
            if let Input::Activate(is_active) = *input
                && self.is_program_active.replace(is_active) != is_active
            {
                report(
                    self.tell_activation(is_active).map(|()| Value::Void),
                    "activation",
                );
            }
        }
    }

    fn tell_activation(&self, is_active: bool) -> krkrz_tjs2::Result<()> {
        let system = krkrz_tjs2::global().get("System")?;
        let handler = system
            .object()?
            .get(if is_active { "onActivate" } else { "onDeactivate" })?;
        if handler.as_object().is_some() {
            krkrz_tjs2::call_value(&handler, None, &[])?;
        }
        match self.main() {
            Some(main) if main.flag_of_script(EXTRA_EVENTS_FLAG) => {
                main.tell_script("onActivateChanged", &[is_active.into(), false.into()])
            }
            _ => Ok(()),
        }
    }

    pub fn deliver(&self, inputs: Vec<Input>) {
        for input in inputs {
            report(self.receive(input).map(|()| Value::Void), "input");
        }
    }

    fn receive(&self, input: Input) -> krkrz_tjs2::Result<()> {
        let position = match &input {
            Input::MouseMove { x, y } | Input::Wheel { x, y, .. } => (*x, *y),
            Input::MouseDown { x, y, .. } | Input::MouseUp { x, y, .. } => (*x, *y),
            Input::Touch { x, y, .. } => (*x as i32, *y as i32),
            Input::OpenMenu => {
                let main = self.main();
                return main.map_or(Ok(()), |window| self.menu_bar.open(&window, None));
            }
            Input::MouseLeave => {
                engine().dialogs.receive(&input);
                self.pointer.take();
                self.hover_menu(None);
                let hovered = self.hovered.take().upgrade().or_else(|| self.main());
                return hovered.map_or(Ok(()), |window| window.receive(Input::MouseLeave, &self.buttons));
            }
            Input::KeyDown { .. } | Input::KeyUp { .. } | Input::KeyPress { .. } => {
                if engine().dialogs.receive(&input) {
                    return Ok(());
                }
                return self.receive_key(input);
            }
            Input::Compose { .. } => return Ok(()),
            Input::Suspend => return save_system_variables(),
            Input::Resize { .. } | Input::FileDrop(_) => {
                return self
                    .main()
                    .map_or(Ok(()), |window| window.receive(input, &self.buttons));
            }
            Input::Back if engine().dialogs.receive(&input) => return Ok(()),
            Input::Activate(_) | Input::Close | Input::Back => {
                if let Input::Activate(is_active) = input {
                    engine().sounds.set_active(is_active);
                }
                let window = self.modal().or_else(|| self.main());
                return window.map_or(Ok(()), |window| window.receive(input, &self.buttons));
            }
        };
        if self.drag(&input, position) {
            return Ok(());
        }
        let captured = self.captured.borrow().upgrade();
        if captured.is_none() && engine().dialogs.receive(&input) {
            self.pointer.set(Some(position));
            self.hover_menu(None);
            return self.leave_windows();
        }
        if self.pointer.replace(Some(position)).is_none() && captured.is_none() {
            self.enter_from_caption(position)?;
        }
        // スクリプトが直前の操作でバーを出していれば、この操作から効くようにする。
        if self.main().is_some_and(|main| self.update_menu(&main)) {
            self.needs_present.set(true);
        }
        if captured.is_none() && self.menu_bar.contains(position.0, position.1) {
            return self.receive_on_menu(&input, position);
        }
        self.hover_menu(None);
        let Some(window) = captured.or_else(|| self.window_at(position)) else {
            return Ok(());
        };
        if matches!(input, Input::MouseDown { .. }) {
            self.activate(&window);
            if !Rc::ptr_eq(&window, &self.main().unwrap_or_else(|| window.clone())) {
                self.bring_to_front(&window);
            }
            if self.press_frame(&window, position)? {
                return Ok(());
            }
            self.captured.replace(Rc::downgrade(&window));
        }
        self.hover(&window)?;
        window.receive(self.localize(&window, input), &self.buttons)?;
        if self.buttons.get() == 0 {
            self.captured.take();
        }
        Ok(())
    }

    /// 上端から入ってきたら、タイトルバーを通ったことを伝える。スクリプトは、これを見てメニューバーを一時的に出す。
    fn enter_from_caption(&self, (x, y): (i32, i32)) -> krkrz_tjs2::Result<()> {
        let is_touch = engine().platform.is_touch_screen();
        let main = self.main().filter(|_| !is_touch && self.modal().is_none());
        let Some(main) = main.filter(|_| (0..ENTRANCE_HEIGHT).contains(&y)) else {
            return Ok(());
        };
        main.tell_script("onNcMouseMove", &[x.into(), y.into(), HIT_CAPTION.into()])?;
        main.tell_script("onNcMouseLeave", &[])
    }

    /// マウスの位置を、メインウィンドウの `left` と `top` と同じ座標で返す。
    pub fn cursor_on_screen(&self) -> (i32, i32) {
        let (x, y) = engine().platform.cursor_position();
        let Some(main) = self.main() else { return (x, y) };
        let (numerator, denominator) = main.zoom.get();
        let zoomed = |length: i32| length * numerator.max(1) / denominator.max(1);
        let (left, top) = main.position();
        (left + zoomed(x), top + zoomed(y))
    }

    /// マウスがメニューバーの上にあるかどうか。メニューを開いている間は、いつも真。
    pub fn is_on_menu_bar(&self) -> bool {
        let is_pointed = |(x, y)| self.menu_bar.contains(x, y);
        self.is_menu_open() || self.pointer.get().is_some_and(is_pointed)
    }

    pub fn is_menu_open(&self) -> bool {
        matches!(*self.front.borrow(), Some(Front::Menu { .. }))
    }

    pub fn has_front(&self) -> bool {
        self.front.borrow().is_some()
    }

    pub fn show_front(&self, front: Front) {
        self.front.replace(Some(front));
        self.needs_present.set(true);
    }

    pub fn close_front(&self) {
        if self.front.take().is_some() {
            self.needs_present.set(true);
        }
    }

    fn hover_menu(&self, item: Option<usize>) {
        if self.menu_bar.hover(item) {
            self.needs_present.set(true);
        }
    }

    /// マウスがウィンドウの上から、ゲームの描かないものの上に移った。
    fn leave_windows(&self) -> krkrz_tjs2::Result<()> {
        let Some(previous) = self.hovered.take().upgrade() else {
            return Ok(());
        };
        engine()
            .platform
            .change_window(WindowChange::Cursor(CursorShape::Arrow));
        previous.receive(Input::MouseLeave, &self.buttons)
    }

    /// メニューバーの上での操作。ゲームには伝えない。
    fn receive_on_menu(&self, input: &Input, (x, y): (i32, i32)) -> krkrz_tjs2::Result<()> {
        self.leave_windows()?;
        // モーダルなウィンドウがある間は使えない。
        let item = self.menu_bar.item_at(x, y).filter(|_| self.modal().is_none());
        self.hover_menu(item);
        match (input, item, self.main()) {
            (
                Input::MouseDown {
                    button: MouseButton::Left,
                    ..
                },
                Some(item),
                Some(main),
            ) => self.menu_bar.open(&main, Some(item)),
            // バーを右クリックすると、スクリプトがバーの表示のしかたを選ぶメニューを出す。
            (
                Input::MouseDown {
                    button: MouseButton::Right,
                    ..
                },
                _,
                Some(main),
            ) => main.tell_script("onNcMouseDown", &Self::frame_click(x, y)),
            (
                Input::MouseUp {
                    button: MouseButton::Right,
                    ..
                },
                _,
                Some(main),
            ) => main.tell_script("onNcMouseUp", &Self::frame_click(x, y)),
            _ => Ok(()),
        }
    }

    fn frame_click(x: i32, y: i32) -> [Value; 4] {
        const RIGHT_BUTTON: i64 = 1;
        [x.into(), y.into(), RIGHT_BUTTON.into(), HIT_MENU.into()]
    }

    /// メニューの操作の間に離されたボタンを、押されたままにしない。
    pub(crate) fn release_buttons(&self) {
        self.buttons.set(0);
        self.captured.take();
    }

    fn hover(&self, window: &Rc<Window>) -> krkrz_tjs2::Result<()> {
        if is_same(window, &self.hovered) {
            return Ok(());
        }
        let previous = self.hovered.replace(Rc::downgrade(window)).upgrade();
        previous.map_or(Ok(()), |previous| {
            previous.receive(Input::MouseLeave, &self.buttons)
        })?;
        engine()
            .platform
            .change_window(WindowChange::Cursor(window.cursor_shape()));
        Ok(())
    }

    /// 入力の位置を、`window` のレイヤーの位置にする。
    fn localize(&self, window: &Rc<Window>, mut input: Input) -> Input {
        let Some(placement) = self.placement(window) else {
            return input;
        };
        match &mut input {
            Input::MouseMove { x, y }
            | Input::Wheel { x, y, .. }
            | Input::MouseDown { x, y, .. }
            | Input::MouseUp { x, y, .. } => (*x, *y) = placement.to_layer(window, (*x, *y)),
            Input::Touch { x, y, .. } => {
                let (left, top) = placement.to_screen(window, (0, 0));
                (*x, *y) = (
                    (*x - f64::from(left)) / placement.scale,
                    (*y - f64::from(top)) / placement.scale,
                );
            }
            _ => {}
        }
        input
    }

    /// 枠の部分を押したときの処理。枠でなければ偽を返す。
    fn press_frame(&self, window: &Rc<Window>, (x, y): (i32, i32)) -> krkrz_tjs2::Result<bool> {
        let Some(placement) = self.placement(window) else {
            return Ok(false);
        };
        if placement.caption.is_some() && placement.close.contains(x, y) {
            window.close()?;
        } else if placement.caption.is_some_and(|caption| caption.contains(x, y)) {
            self.start_moving(window, (x, y));
        }
        Ok(!placement.content.contains(x, y))
    }

    pub(super) fn start_moving(&self, window: &Rc<Window>, position: (i32, i32)) {
        self.moving.replace(Some((Rc::downgrade(window), position)));
        self.captured.take();
        self.buttons.set(0);
    }

    /// ウィンドウを動かしている間は、その操作だけをする。
    fn drag(&self, input: &Input, position: (i32, i32)) -> bool {
        let Some((window, last)) = self.moving.take() else {
            return false;
        };
        let Some((window, main)) = window.upgrade().zip(self.main()) else {
            return false;
        };
        if matches!(input, Input::MouseUp { .. }) {
            return true;
        }
        let (numerator, denominator) = main.zoom.get();
        let moved = |from: i32, to: i32| (to - from) * numerator.max(1) / denominator.max(1);
        let (left, top) = window.position();
        window.set_position(left + moved(last.0, position.0), top + moved(last.1, position.1));
        self.moving.replace(Some((Rc::downgrade(&window), position)));
        true
    }

    fn receive_key(&self, input: Input) -> krkrz_tjs2::Result<()> {
        let Some(window) = self.key_target() else {
            return Ok(());
        };
        if matches!(input, Input::KeyPress { .. }) && self.skips_text.get() {
            return Ok(());
        }
        if let Input::KeyDown { key, repeat: false } = input {
            self.skips_text.set(window.press_menu(key)?);
            if self.skips_text.get() {
                return Ok(());
            }
        }
        if window.flag("useMouseKey") {
            let (x, y) = engine().platform.cursor_position();
            let as_button = |key: &u16| mouse_key::button_for(*key);
            match &input {
                Input::KeyDown { key, repeat } if as_button(key).is_some() => {
                    let button = as_button(key).unwrap_or(MouseButton::Left);
                    return if *repeat {
                        Ok(())
                    } else {
                        self.receive(Input::MouseDown { x, y, button })
                    };
                }
                Input::KeyUp { key } if as_button(key).is_some() => {
                    let button = as_button(key).unwrap_or(MouseButton::Left);
                    return self.receive(Input::MouseUp { x, y, button });
                }
                Input::KeyDown { key, .. } if mouse_key::is_direction(*key) => return Ok(()),
                Input::KeyPress { text } if matches!(text.as_str(), "\r" | " " | "\u{1b}") => return Ok(()),
                _ => {}
            }
        }
        window.receive(input, &self.buttons)
    }

    /// 時間がたつと変わることを進める。
    pub fn advance(&self, now: u64) {
        let platform = &engine().platform;
        if let Some(window) = self.key_target().filter(|window| window.flag("useMouseKey"))
            && let Some((x, y)) = window.mouse_key.advance(now)
        {
            let (left, top) = platform.cursor_position();
            platform.change_window(WindowChange::CursorPosition {
                x: left + x,
                y: top + y,
            });
        }
        self.all().iter().for_each(|window| window.advance_hint(now));
        let (width, height) = platform.screen_size();
        let is_portrait = Some(height > width);
        if width > 0
            && self
                .is_portrait
                .replace(is_portrait)
                .is_some_and(|before| Some(before) != is_portrait)
        {
            let args = [self.orientation(), 0, 32, i64::from(width), i64::from(height)].map(Value::from);
            for window in self.all() {
                report(
                    window.fire("onDisplayRotate", &args).map(|()| Value::Void),
                    "onDisplayRotate",
                );
            }
        }
    }

    /// 縦長なら 1、横長なら 2。
    pub(super) fn orientation(&self) -> i64 {
        let (width, height) = engine().platform.screen_size();
        if height > width { 1 } else { 2 }
    }

    /// 文字を入力するレイヤーにフォーカスがある間だけ、日本語入力を使えるようにする。
    fn follow_text_input(&self) {
        match &*self.front.borrow() {
            Some(Front::TextBox { .. }) => return,
            Some(_) => return self.set_text_input(None),
            None => {}
        }
        let window = self.key_target();
        let area = window.as_ref().and_then(|window| {
            window
                .managers()
                .iter()
                .find_map(|manager| manager.focused()?.text_input_area())
        });
        let area = area
            .zip(window)
            .map(|(area, window)| match self.placement(&window) {
                Some(placement) => {
                    let (left, top) = placement.to_screen(&window, (area.left, area.top));
                    Rect::new(left, top, area.width(), area.height())
                }
                None => area,
            });
        self.set_text_input(area);
    }

    pub fn set_text_input(&self, area: Option<Rect>) {
        if self.text_input.replace(area) != area {
            engine().platform.change_window(WindowChange::TextInput(area));
        }
    }

    pub fn draw(&self) {
        let Some(main) = self.main() else { return };
        self.follow_text_input();
        let shown = self.shown();
        let is_changed = shown
            .iter()
            .chain([&main])
            .fold(false, |changed, window| window.update_screen() | changed);
        if is_changed
            | self.update_menu(&main)
            | engine().dialogs.update()
            | engine().videos.take_changed()
            | self.needs_present.take()
        {
            self.present();
            let hovered = self.hovered.borrow().upgrade().unwrap_or(main);
            hovered.recheck_mouse();
        }
    }

    fn update_menu(&self, main: &Window) -> bool {
        let Some(bounds) = self.bounds() else { return false };
        let is_changed = self.menu_bar.update(main, (bounds.width(), bounds.height()));
        is_changed.unwrap_or_else(|error| {
            report(Err::<Value, _>(error), "menu");
            false
        })
    }

    /// `picture` に、表示中のメニューバーと、手前に開いているものを付ける。
    fn frame(&self, picture: &Bitmap) -> Frame {
        let cover = self.cover.borrow();
        let game = cover
            .as_ref()
            .filter(|cover| cover.bounds() == picture.bounds())
            .unwrap_or(picture);
        let mut frame = self.menu_bar.attach(game);
        frame.overlay = engine().dialogs.overlay();
        match &*self.front.borrow() {
            Some(Front::Menu { bar, overlay }) => {
                frame.bar = bar.clone().or(frame.bar);
                frame.overlay = Picture::stacked(frame.overlay, overlay.clone());
            }
            Some(Front::Dialog(dialog)) => {
                frame.overlay = Picture::stacked(frame.overlay, Some(dialog.clone()))
            }
            Some(Front::TextBox { picture, area }) => {
                let mut game = game.clone();
                darken(&mut game);
                game.copy(area.left, area.top, picture, *area);
                frame.game = Picture::from(&game);
                frame.overlay = None;
            }
            None => {}
        }
        frame
    }

    /// 画面の代わりに見せる画像を決める。
    pub fn set_cover(&self, cover: Option<Bitmap>) {
        self.cover.replace(cover);
        self.needs_present.set(true);
    }

    /// メインウィンドウの画像に、ほかのウィンドウを重ねたもの。
    pub fn picture(&self) -> Option<Bitmap> {
        let main = self.main()?;
        let bounds = self.bounds()?;
        let mut screen = main.screen();
        if screen.bounds().is_empty() {
            screen = Bitmap::new(bounds.width(), bounds.height(), 0xff00_0000);
        }
        engine().videos.draw(&mut screen);
        for window in self.shown() {
            Placement::new(&window, &main, bounds).draw(&window, &mut screen);
        }
        Some(screen)
    }

    fn present(&self) {
        let Some(screen) = self.picture() else { return };
        engine().platform.present(&self.frame(&screen));
    }

    /// ゲームの画像はそのままで、並べて動かすダイアログの変化だけを画面に出す。
    pub fn refresh_dialogs(&self) {
        if engine().dialogs.update() {
            self.present();
        }
    }

    /// ゲームの外の画像を表示した後に、元の画面に戻す。
    pub fn redraw(&self) {
        self.present();
        if let Some(window) = self.hovered.borrow().upgrade().or_else(|| self.main()) {
            engine()
                .platform
                .change_window(WindowChange::Cursor(window.cursor_shape()));
        }
    }

    /// カーソルの形を決めるウィンドウかどうか。
    pub(super) fn owns_cursor(&self, window: &Window) -> bool {
        let hovered = self.hovered.borrow().upgrade().or_else(|| self.main());
        !self.has_front()
            && !engine().dialogs.is_pointed()
            && hovered.is_some_and(|hovered| std::ptr::eq(&*hovered, window))
    }

    /// マウスの位置を、`window` のレイヤーの位置で返す。
    pub(super) fn cursor_in(&self, window: &Rc<Window>) -> (i32, i32) {
        let position = engine().platform.cursor_position();
        self.placement(window)
            .map_or(position, |placement| placement.to_layer(window, position))
    }

    pub(super) fn set_cursor_position(&self, window: &Rc<Window>, position: (i32, i32)) {
        let (x, y) = self
            .placement(window)
            .map_or(position, |placement| placement.to_screen(window, position));
        engine()
            .platform
            .change_window(WindowChange::CursorPosition { x, y });
    }
}
