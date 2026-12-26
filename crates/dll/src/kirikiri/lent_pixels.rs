//! レイヤーの画素を、DLL が読み書きできる場所に貸す。

use std::{cell::RefCell, rc::Rc};

use krkrz_core::{
    engine::try_engine,
    extension::{Layer, PixelLender, Plane},
};
use krkrz_graphics::{Bitmap, Mask};
use krkrz_tjs2::{Error, Result};

use crate::runtime::with;

/// 貸している画素。DLL の最も外側の関数が終わるまで残す。
#[derive(Default)]
pub struct LentPixels(RefCell<Vec<Lent>>);

struct Lent {
    layer: Rc<Layer>,
    address: u32,
    for_write: bool,
    /// 最後に写したときの画像。
    shown: Picture,
}

#[derive(Clone)]
enum Picture {
    Main(Bitmap),
    Province(Mask),
}

impl Picture {
    fn of(layer: &Layer, plane: Plane) -> Result<Self> {
        let missing = || Error::message("レイヤーに画像がありません");
        match plane {
            Plane::Main => layer.image().map(Self::Main).ok_or_else(missing),
            Plane::Province => {
                let size = layer.image().ok_or_else(missing)?.bounds();
                let province = layer.province();
                let province = province.unwrap_or_else(|| Mask::new(size.width(), size.height(), 0));
                Ok(Self::Province(province))
            }
        }
    }

    fn plane(&self) -> Plane {
        match self {
            Self::Main(_) => Plane::Main,
            Self::Province(_) => Plane::Province,
        }
    }

    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Main(own), Self::Main(other)) => own.is_same(other),
            (Self::Province(own), Self::Province(other)) => own.is_same(other),
            _ => false,
        }
    }

    /// バイト数。
    fn size(&self) -> u32 {
        match self {
            Self::Main(image) => image.pixels().len() as u32 * 4,
            Self::Province(image) => image.pixels().len() as u32,
        }
    }

    fn copy_to(&self, bytes: &mut [u8]) {
        match self {
            Self::Main(image) => {
                let targets = bytes.as_chunks_mut().0.iter_mut();
                targets
                    .zip(image.pixels())
                    .for_each(|(target, pixel)| *target = pixel.to_le_bytes());
            }
            Self::Province(image) => bytes.copy_from_slice(image.pixels()),
        }
    }

    /// `bytes` が違っていれば、それを画素とする画像を返す。
    fn changed(&self, bytes: &[u8]) -> Option<Self> {
        match self {
            Self::Main(image) => {
                let pixels = bytes.as_chunks().0.iter().map(|pixel| u32::from_le_bytes(*pixel));
                let is_changed = !pixels.clone().eq(image.pixels().iter().copied());
                is_changed.then(|| {
                    Self::Main(Bitmap::from_pixels(
                        image.width(),
                        image.height(),
                        pixels.collect(),
                    ))
                })
            }
            Self::Province(image) => (bytes != image.pixels())
                .then(|| Self::Province(Mask::from_pixels(image.width(), image.height(), bytes.to_vec()))),
        }
    }

    fn show_on(&self, layer: &Layer) -> Result<()> {
        match self {
            Self::Main(image) => layer.show_image(image),
            Self::Province(image) => layer.edit_province(|own, _| *own = image.clone()),
        }
    }
}

impl Lent {
    /// レイヤーの画像が変わっていれば、写し直す。大きさが変わったものは、もう使えない。
    fn refresh(&mut self) -> Result<()> {
        let picture = Picture::of(&self.layer, self.shown.plane())?;
        if !picture.is_same(&self.shown) && picture.size() == self.shown.size() {
            self.fill(picture);
        }
        Ok(())
    }

    fn fill(&mut self, picture: Picture) {
        with(|runtime| {
            if let Some(bytes) = runtime.memory().slice_mut(self.address, picture.size()) {
                picture.copy_to(bytes);
            }
        });
        self.shown = picture;
    }

    /// DLL が書き換えた画素を、レイヤーに戻す。
    fn give_back(&mut self) -> Result<()> {
        if !self.for_write {
            return Ok(());
        }
        let changed = with(|runtime| {
            let bytes = runtime.memory().slice(self.address, self.shown.size())?;
            self.shown.changed(bytes)
        });
        if let Some(picture) = changed {
            picture.show_on(&self.layer)?;
            self.shown = picture;
        }
        Ok(())
    }
}

impl LentPixels {
    pub fn install(self: Rc<Self>) {
        // 復号プラグインのスレッドには、画像を貸すエンジンがない。
        if let Some(engine) = try_engine() {
            *engine.pixel_lender.borrow_mut() = Some(self);
        }
    }

    /// 本体の処理を呼ぶ前に、書き換えられた画素を見せる。
    pub fn show(&self) -> Result<()> {
        self.0.borrow_mut().iter_mut().try_for_each(Lent::give_back)
    }

    /// 本体の処理が変えた画像を、DLL に見せる。
    pub fn refresh(&self) -> Result<()> {
        self.0.borrow_mut().iter_mut().try_for_each(Lent::refresh)
    }

    /// すべての画素を返してもらう。
    pub fn finish(&self) -> Result<()> {
        let mut result = Ok(());
        for mut lent in self.0.take() {
            result = result.and(lent.give_back());
            with(|runtime| runtime.release(lent.address));
        }
        result
    }
}

impl PixelLender for LentPixels {
    fn lend(&self, layer: &Rc<Layer>, plane: Plane, for_write: bool) -> Result<u32> {
        // スクリプトが直接読んだときは、返してもらう機会がない。
        if !with(|runtime| runtime.is_running()) {
            return Ok(0);
        }
        let picture = Picture::of(layer, plane)?;
        let mut all = self.0.borrow_mut();
        let known = all.iter_mut().find(|lent| {
            Rc::ptr_eq(&lent.layer, layer)
                && lent.shown.plane() == plane
                && lent.shown.size() == picture.size()
        });
        if let Some(lent) = known {
            lent.for_write |= for_write;
            lent.refresh()?;
            return Ok(lent.address);
        }
        let address = with(|runtime| runtime.allocate(picture.size()));
        let mut lent = Lent {
            layer: layer.clone(),
            address,
            for_write,
            shown: picture.clone(),
        };
        lent.fill(picture);
        all.push(lent);
        Ok(address)
    }
}
