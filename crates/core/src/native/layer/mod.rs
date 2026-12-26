//! 画面を組み立てる `Layer` クラス。

mod canvas;
mod compose;
mod drawing;
mod input;
mod lending;
mod script;
mod stretch;
mod transition;
mod tree;

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use krkrz_graphics::{Bitmap, Mask, Method, Rect, color_map::Surface};
use krkrz_tjs2::{Error, Native, Object, Result, Value};

use canvas::Canvas;

use crate::{engine::engine, events::Action, font::FontSpec};

pub use drawing::{Source, corners, layer as layer_of, script_glyph, source, stretch_option};
pub use input::{Manager, TreeOwner};
pub use lending::{PixelLender, Plane};
pub use script::{face_from_number, gamma, register, text_style};
pub use stretch::Stretch;
pub(crate) use transition::BuiltIn;
pub use transition::{Options, Transitions};

/// 描画関数が書き換える対象。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawFace {
    Alpha,
    AddAlpha,
    Opaque,
    Mask,
    Province,
}

/// `ltAlpha` など、レイヤーの重ね方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerType(pub i64);

impl LayerType {
    pub const BINDER: Self = Self(0);
    pub const OPAQUE: Self = Self(1);
    pub const ALPHA: Self = Self(2);
    pub const ADD_ALPHA: Self = Self(12);

    fn can_have_image(self) -> bool {
        !matches!(self.0, 0 | 6 | 7)
    }

    fn face(self) -> DrawFace {
        match self.0 {
            2 | 13..=28 => DrawFace::Alpha,
            12 => DrawFace::AddAlpha,
            _ => DrawFace::Opaque,
        }
    }

    /// このレイヤーの画像に、子を重ねるときの扱い。
    fn surface(self) -> Surface {
        match self.0 {
            0 | 2 | 6 | 7 | 13..=28 => Surface::Alpha,
            12 => Surface::AddAlpha,
            _ => Surface::Opaque { hold_alpha: false },
        }
    }

    fn neutral_color(self) -> u32 {
        match self.0 {
            0..=2 | 4 | 5 | 9 | 15 | 16 | 23 | 25 => 0x00ff_ffff,
            18..=20 => 0x0080_8080,
            _ => 0,
        }
    }

    /// `surface` の画像に重ねるための計算。
    pub fn method(self, surface: Surface) -> Method {
        let choose = |opaque, alpha, add_alpha| match surface {
            Surface::Opaque { .. } => opaque,
            Surface::Alpha => alpha,
            Surface::AddAlpha => add_alpha,
        };
        match self.0 {
            1 => choose(Method::Copy, Method::CopyOnAlpha, Method::CopyOnAddAlpha),
            3 => Method::Add,
            4 => Method::Subtract,
            5 => Method::Multiply,
            8 => Method::Dodge,
            9 => Method::Darken,
            10 => Method::Lighten,
            11 => Method::Screen,
            12 => choose(
                Method::AddAlpha,
                Method::AddAlphaOnAlpha,
                Method::AddAlphaOnAddAlpha,
            ),
            13 => Method::PsNormal,
            14 => Method::PsAdditive,
            15 => Method::PsSubtractive,
            16 => Method::PsMultiplicative,
            17 => Method::PsScreen,
            18 => Method::PsOverlay,
            19 => Method::PsHardLight,
            20 => Method::PsSoftLight,
            21 => Method::PsColorDodge,
            22 => Method::PsColorDodge5,
            23 => Method::PsColorBurn,
            24 => Method::PsLighten,
            25 => Method::PsDarken,
            26 => Method::PsDifference,
            27 => Method::PsDifference5,
            28 => Method::PsExclusion,
            _ => choose(Method::Alpha, Method::AlphaOnAlpha, Method::AlphaOnAddAlpha),
        }
    }
}

pub struct Layer {
    myself: Weak<Layer>,
    action: Action,
    manager: RefCell<Option<Rc<Manager>>>,
    parent: RefCell<Weak<Layer>>,
    /// 奥から手前の順。
    children: RefCell<Vec<Rc<Layer>>>,
    is_shut_down: Cell<bool>,

    name: RefCell<String>,
    visible: Cell<bool>,
    opacity: Cell<i32>,
    left: Cell<i32>,
    top: Cell<i32>,
    width: Cell<i32>,
    height: Cell<i32>,
    /// 子の順番を、番号で指定しているかどうか。
    absolute_order_mode: Cell<bool>,
    absolute_order: Cell<i32>,

    kind: Cell<LayerType>,
    face: Cell<Option<DrawFace>>,
    hold_alpha: Cell<bool>,
    neutral_color: Cell<u32>,
    image: Canvas,
    province: RefCell<Option<Mask>>,
    image_left: Cell<i32>,
    image_top: Cell<i32>,
    image_modified: Cell<bool>,
    /// 直前の描画で変わった範囲。
    last_change: Cell<Rect>,
    clip: Cell<Rect>,
    font: RefCell<Rc<RefCell<FontSpec>>>,
    font_object: RefCell<Option<Object>>,

    enabled: Cell<bool>,
    was_enabled: Cell<bool>,
    focusable: Cell<bool>,
    joins_focus_chain: Cell<bool>,
    hits_province: Cell<bool>,
    hit_threshold: Cell<i32>,
    /// `onHitTest` で決まった当たり判定。
    hit_result: Cell<bool>,
    /// `onBeforeFocus` などで選び直された相手。
    focus_result: RefCell<Option<Rc<Layer>>>,
    cursor: Cell<i64>,
    hint: RefCell<String>,
    shows_parent_hint: Cell<bool>,
    ignores_hint: Cell<bool>,
    uses_attention: Cell<bool>,
    attention: Cell<(i32, i32)>,
    ime_mode: Cell<i64>,
    stretch: Cell<Stretch>,

    calls_paint: Cell<bool>,
    is_cached: Cell<bool>,
    /// 子まで重ねた画像。自身か子が変わると捨てる。
    composite: RefCell<Option<Bitmap>>,
    transition: RefCell<Option<transition::Running>>,
    /// 自身を切り替え後の画像として使っているレイヤー。
    transition_target: RefCell<Weak<Layer>>,
}

impl Native for Layer {
    fn invalidate(&self) {
        self.is_shut_down.set(true);
        let _ = self.stop_transition();
        let target = self.transition_target.borrow().upgrade();
        if let Some(target) = target {
            let _ = target.stop_transition();
        }
        let owner = self.action.owner();
        if let Some(owner) = &owner {
            engine().events.cancel(owner);
        }
        self.part();
        if self.is_primary() {
            self.manager().inspect(|manager| manager.detach_primary());
        }
        for child in self.children() {
            child.part();
        }
        self.manager.replace(None);
        if let Some(font) = self.font_object.take() {
            let _ = font.invalidate();
        }
        self.image.replace(None);
        self.province.replace(None);
        self.composite.replace(None);
        self.action.clear();
    }
}

impl Layer {
    fn new() -> Rc<Self> {
        let neutral_color = LayerType::ALPHA.neutral_color();
        Rc::new_cyclic(|myself| Self {
            myself: myself.clone(),
            action: Action::default(),
            manager: RefCell::default(),
            parent: RefCell::default(),
            children: RefCell::default(),
            is_shut_down: Cell::new(false),
            name: RefCell::default(),
            visible: Cell::new(false),
            opacity: Cell::new(255),
            left: Cell::new(0),
            top: Cell::new(0),
            width: Cell::new(32),
            height: Cell::new(32),
            absolute_order_mode: Cell::new(false),
            absolute_order: Cell::new(0),
            kind: Cell::new(LayerType::ALPHA),
            face: Cell::new(None),
            hold_alpha: Cell::new(false),
            neutral_color: Cell::new(neutral_color),
            image: Canvas::new(Bitmap::new(32, 32, neutral_color)),
            province: RefCell::default(),
            image_left: Cell::new(0),
            image_top: Cell::new(0),
            image_modified: Cell::new(false),
            last_change: Cell::default(),
            clip: Cell::new(Rect::new(0, 0, 32, 32)),
            font: RefCell::default(),
            font_object: RefCell::default(),
            enabled: Cell::new(true),
            was_enabled: Cell::new(true),
            focusable: Cell::new(false),
            joins_focus_chain: Cell::new(true),
            hits_province: Cell::new(false),
            hit_threshold: Cell::new(16),
            hit_result: Cell::new(false),
            focus_result: RefCell::default(),
            cursor: Cell::new(0),
            hint: RefCell::default(),
            shows_parent_hint: Cell::new(true),
            ignores_hint: Cell::new(false),
            uses_attention: Cell::new(false),
            attention: Cell::new((0, 0)),
            ime_mode: Cell::new(0),
            stretch: Cell::default(),
            calls_paint: Cell::new(false),
            is_cached: Cell::new(false),
            composite: RefCell::default(),
            transition: RefCell::default(),
            transition_target: RefCell::default(),
        })
    }

    /// `image` だけを持ち、どこにも表示しないレイヤー。
    pub fn on_bitmap(image: Bitmap, face: DrawFace, holds_alpha: bool, clip: Option<Rect>) -> Rc<Self> {
        let layer = Self::new();
        layer
            .clip
            .set(clip.map_or(image.bounds(), |clip| clip.intersect(&image.bounds())));
        layer.face.set(Some(face));
        layer.hold_alpha.set(holds_alpha);
        layer.image.replace(Some(image));
        layer
    }

    /// 描き終わった画像と、最後に変わった範囲。
    pub fn into_bitmap(&self) -> (Bitmap, Rect) {
        (
            self.image.take().unwrap_or_else(|| Bitmap::new(0, 0, 0)),
            self.last_change.get(),
        )
    }

    pub fn image_bounds(&self) -> Rect {
        self.image.bounds().unwrap_or_default()
    }

    fn shared(&self) -> Rc<Self> {
        self.myself.upgrade().expect("使用中")
    }

    pub fn owner(&self) -> Option<Object> {
        self.action.owner()
    }

    pub fn owner_value(&self) -> Value {
        self.owner().into()
    }

    pub fn manager(&self) -> Option<Rc<Manager>> {
        self.manager.borrow().clone()
    }

    pub fn parent(&self) -> Option<Rc<Layer>> {
        self.parent.borrow().upgrade()
    }

    pub fn children(&self) -> Vec<Rc<Layer>> {
        self.children.borrow().clone()
    }

    pub fn is_primary(&self) -> bool {
        self.manager()
            .and_then(|manager| manager.primary())
            .is_some_and(|primary| std::ptr::eq(&*primary, self))
    }

    /// 自身を基準とした範囲。
    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width.get(), self.height.get())
    }

    /// 親を基準とした範囲。
    fn area(&self) -> Rect {
        self.bounds().offset(self.left.get(), self.top.get())
    }

    pub fn position(&self) -> (i32, i32) {
        (self.left.get(), self.top.get())
    }

    pub fn size(&self) -> (i32, i32) {
        (self.width.get(), self.height.get())
    }

    /// スクリプトのイベント関数を呼ぶ。
    pub(super) fn fire(&self, name: &str, args: &[Value]) -> Result<()> {
        match self.owner().filter(|_| !self.is_shut_down.get()) {
            Some(owner) => owner.call(name, args).map(drop),
            None => Ok(()),
        }
    }

    pub fn image(&self) -> Option<Bitmap> {
        self.image.borrow().clone()
    }

    /// 画像の大きさを合わせ、全体を `image` に置き換える。
    pub fn show_image(&self, image: &Bitmap) -> Result<()> {
        if self.image.bounds() != Some(image.bounds()) {
            self.set_image_size(image.width(), image.height())?;
        }
        self.edit_image(|own, _| {
            *own = image.clone();
            image.bounds()
        })
    }

    pub fn province(&self) -> Option<Mask> {
        self.province.borrow().clone()
    }

    /// 画像を直接書き換える。`operation` は書き換えた範囲を返す。
    pub fn edit_image(&self, operation: impl FnOnce(&mut Bitmap, Rect) -> Rect) -> Result<()> {
        let mut image = self.image.borrow_mut();
        let changed = operation(image.as_mut().ok_or_else(not_drawable)?, self.clip.get());
        drop(image);
        self.image_changed(changed);
        Ok(())
    }

    /// 画像の `area` の部分が変わったことを知らせる。
    fn image_changed(&self, area: Rect) {
        self.last_change.set(area);
        if !area.is_empty() {
            self.image_modified.set(true);
            self.update(area.offset(self.image_left.get(), self.image_top.get()));
        }
    }

    pub fn kind(&self) -> LayerType {
        self.kind.get()
    }

    fn draw_face(&self) -> DrawFace {
        self.face.get().unwrap_or_else(|| self.kind.get().face())
    }

    /// 描画関数から見た、自身の画像の不透明度の扱い。
    pub(crate) fn draw_surface(&self) -> Result<Surface> {
        match self.draw_face() {
            DrawFace::Alpha => Ok(Surface::Alpha),
            DrawFace::AddAlpha => Ok(Surface::AddAlpha),
            DrawFace::Opaque => Ok(Surface::Opaque {
                hold_alpha: self.hold_alpha.get(),
            }),
            DrawFace::Mask | DrawFace::Province => {
                Err(Error::message("この描画方式では、指定された操作はできません"))
            }
        }
    }
}

fn not_drawable() -> Error {
    Error::message("このレイヤータイプは画像を持てません")
}
