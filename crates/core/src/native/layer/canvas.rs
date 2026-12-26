//! レイヤーの画像の置き場所。

use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    rc::Rc,
};

use krkrz_graphics::{Bitmap, Rect, affine::Transformed};

use crate::images::LoadedImage;

/// 変形する元の画像。
pub enum TransformSource {
    Ready(Bitmap),
    /// まだ裏で展開している。
    Loading(Rc<LoadedImage>),
}

impl TransformSource {
    pub fn bitmap(&self) -> &Bitmap {
        match self {
            Self::Ready(image) => image,
            Self::Loading(loading) => loading.bitmap(),
        }
    }
}

impl From<&Bitmap> for TransformSource {
    fn from(image: &Bitmap) -> Self {
        Self::Ready(image.clone())
    }
}

type Transform = Box<dyn FnOnce(&Bitmap) -> Transformed>;

/// 全体を置き換える、後回しにした処理。
enum Pending {
    /// 裏で展開している画像を受け取る。
    Loaded(Rc<LoadedImage>),
    Fill(u32),
    /// 元の画像の展開が終わってから変形する。
    Transform(Rc<LoadedImage>, Transform),
    Transformed(Transformed),
}

/// 読み込んだ画像の受け取りと、全体の塗りつぶしと変形は、画像が使われるまで後回しにする。
///
/// 塗りつぶしは、直後に全体を描き直すスクリプトが多い。変形は、1 度しか重ねないなら、重ねながら計算するほうが速い。
pub struct Canvas {
    image: RefCell<Option<Bitmap>>,
    pending: RefCell<Option<Pending>>,
    /// 後回しにした変形を、もう 1 度重ねた。
    is_reused: Cell<bool>,
}

impl Canvas {
    pub fn new(image: Bitmap) -> Self {
        Self {
            image: RefCell::new(Some(image)),
            pending: RefCell::default(),
            is_reused: Cell::default(),
        }
    }

    fn settle(&self) {
        if let Some(pending) = self.pending.take()
            && let Some(image) = &mut *self.image.borrow_mut()
        {
            match pending {
                Pending::Loaded(loaded) => *image = loaded.bitmap().clone(),
                Pending::Fill(color) => image.fill(image.bounds(), color),
                Pending::Transform(source, transform) => transform(source.bitmap()).draw(image),
                Pending::Transformed(picture) => picture.draw(image),
            }
        }
    }

    /// 元の画像が揃うのを待って、変形の準備を済ませる。
    fn prepare_transform(&self) {
        let mut pending = self.pending.borrow_mut();
        *pending = match pending.take() {
            Some(Pending::Transform(source, transform)) => {
                Some(Pending::Transformed(transform(source.bitmap())))
            }
            other => other,
        };
    }

    /// 画像の範囲。画像がなければ `None`。
    pub fn bounds(&self) -> Option<Rect> {
        match &*self.pending.borrow() {
            Some(Pending::Loaded(loaded)) => Some(loaded.bounds()),
            _ => self.image.borrow().as_ref().map(Bitmap::bounds),
        }
    }

    pub fn borrow(&self) -> Ref<'_, Option<Bitmap>> {
        self.settle();
        self.image.borrow()
    }

    pub fn borrow_mut(&self) -> RefMut<'_, Option<Bitmap>> {
        self.settle();
        self.image.borrow_mut()
    }

    /// 1 つの画素。後回しにした描画は、全体を計算せずに済ませる。
    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        self.prepare_transform();
        match &*self.pending.borrow() {
            Some(Pending::Transform(..)) => unreachable!("準備は済んでいる"),
            Some(Pending::Fill(color)) => self.bounds()?.contains(x, y).then_some(*color),
            Some(Pending::Transformed(picture)) => picture.pixel(x, y),
            Some(Pending::Loaded(loaded)) => loaded.bitmap().get(x, y),
            None => self.image.borrow().as_ref()?.get(x, y),
        }
    }

    /// 重ねながら計算するほうがよい変形。同じものを何度も重ねるなら、`borrow` で計算の済んだ画像を使う。
    pub fn transformed(&self) -> Option<Transformed> {
        self.prepare_transform();
        match &*self.pending.borrow() {
            Some(Pending::Transformed(picture)) if !self.is_reused.replace(true) => Some(picture.clone()),
            _ => None,
        }
    }

    /// 読み込んだ画像の中身が要らなくなったので、展開を待たずに、大きさだけを引き継ぐ。
    fn forget_loaded(&self) {
        if let Some(Pending::Loaded(loaded)) = &*self.pending.borrow() {
            let bounds = loaded.bounds();
            self.image
                .replace(Some(Bitmap::new(bounds.width(), bounds.height(), 0)));
        }
    }

    /// 全体を塗りつぶす。
    pub fn fill(&self, color: u32) {
        self.forget_loaded();
        self.pending.replace(Some(Pending::Fill(color)));
    }

    /// 全体を、変形した画像で置き換える。
    pub fn transform(
        &self,
        source: TransformSource,
        transform: impl FnOnce(&Bitmap) -> Transformed + 'static,
    ) {
        self.forget_loaded();
        self.is_reused.set(false);
        self.pending.replace(Some(match source {
            TransformSource::Ready(image) => Pending::Transformed(transform(&image)),
            TransformSource::Loading(loading) => Pending::Transform(loading, Box::new(transform)),
        }));
    }

    /// 読み込んだ画像に置き換える。
    pub fn load(&self, image: Rc<LoadedImage>) {
        self.image.replace(Some(Bitmap::new(0, 0, 0)));
        self.pending.replace(Some(Pending::Loaded(image)));
    }

    /// まだ受け取っていない画像。
    pub fn loading(&self) -> Option<Rc<LoadedImage>> {
        match &*self.pending.borrow() {
            Some(Pending::Loaded(loaded)) => Some(loaded.clone()),
            _ => None,
        }
    }

    pub fn replace(&self, image: Option<Bitmap>) {
        self.pending.take();
        self.image.replace(image);
    }

    pub fn take(&self) -> Option<Bitmap> {
        self.settle();
        self.image.take()
    }
}
