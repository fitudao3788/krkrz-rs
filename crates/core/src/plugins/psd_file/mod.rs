//! `PSD`。Photoshop の画像を読み、書き換え、重ねて描く。

mod convert;
mod describe;
mod draw;
mod edit;
mod info;
mod path;
mod text;

use std::{cell::RefCell, rc::Rc, sync::Arc};

use krkrz_graphics::{
    Bitmap,
    psd::{Layer, Psd, composite::Cache},
};
use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value};

use crate::{engine::engine, native::layer::Layer as Screen};
use convert::{BLENDS, int};

const COLOR_MODES: [(&str, i64); 8] = [
    ("bitmap", 0),
    ("grayscale", 1),
    ("indexed", 2),
    ("rgb", 3),
    ("cmyk", 4),
    ("multichannel", 7),
    ("duotone", 8),
    ("lab", 9),
];

const LAYER_KINDS: [&str; 6] = ["normal", "hidden", "folder", "adjust", "fill", "text"];

#[derive(Default)]
struct PsdFile {
    psd: RefCell<Option<Arc<Psd>>>,
    /// `psd://` で使う名前。
    name: RefCell<Option<String>>,
    /// 合成の途中の画像。
    cache: RefCell<Cache>,
}

impl Native for PsdFile {}

fn no_data() -> Error {
    Error::message("no data")
}

impl PsdFile {
    fn loaded(&self) -> Result<Arc<Psd>> {
        self.psd.borrow().clone().ok_or_else(no_data)
    }

    fn replace(&self, psd: Option<Psd>, name: Option<String>) -> bool {
        let is_loaded = psd.is_some();
        self.psd.replace(psd.map(Arc::new));
        self.name.replace(name);
        self.content_changed();
        is_loaded
    }

    /// `psd://` から、今の中身を読めるようにする。
    fn content_changed(&self) {
        self.cache.borrow_mut().clear();
        if let (Some(psd), Some(name)) = (&*self.psd.borrow(), &*self.name.borrow()) {
            engine().storage.borrow_mut().share_photoshop(name, psd);
        }
    }

    /// 読み込んだものを書き換える。まだ読み込んでいなければ `None`。
    fn change<T>(&self, change: impl FnOnce(&mut Psd) -> T) -> Option<T> {
        let result = self
            .psd
            .borrow_mut()
            .as_mut()
            .map(|psd| change(Arc::make_mut(psd)));
        self.content_changed();
        result
    }
}

fn psd(call: &Call) -> Result<Arc<Psd>> {
    call.native::<PsdFile>()?.loaded()
}

fn load(call: &Call) -> Result<Value> {
    let file: Rc<PsdFile> = call.native()?;
    let name: String = call.get(0)?;
    let bytes = engine().storage.borrow_mut().read(&name);
    let psd = bytes.and_then(Psd::new).ok();
    Ok(int(file.replace(psd, Some(name))))
}

fn load_octet(call: &Call) -> Result<Value> {
    let file: Rc<PsdFile> = call.native()?;
    let Value::Octet(bytes) = call.arg(0) else {
        return Err(Error::message("not octet"));
    };
    Ok(int(file.replace(Psd::new(bytes.to_vec()).ok(), None)))
}

fn assign_ids(call: &Call) -> Result<Value> {
    let file: Rc<PsdFile> = call.native()?;
    let base = call.get_or(0, 0)?;
    let count = file.change(|psd| psd.assign_ids(base)).ok_or_else(no_data)?;
    Ok(int(count as i64))
}

fn layer(psd: &Psd, index: i64) -> Result<&Layer> {
    usize::try_from(index)
        .ok()
        .and_then(|index| psd.layers.get(index))
        .ok_or_else(|| Error::message("not such layer"))
}

fn screen(value: &Value) -> Result<(Object, Rc<Screen>)> {
    value
        .as_object()
        .and_then(|object| Some((object.clone(), object.native()?)))
        .ok_or_else(|| Error::message("not layer"))
}

/// レイヤーと画像の大きさを、`image` に合わせて置き換える。
fn show(target: &Object, screen: &Screen, image: &Bitmap) -> Result<()> {
    let (width, height) = (int(image.width()), int(image.height()));
    // 画像を大きくするときは、画像の大きさを変えた後でないと、レイヤーを広げられない。
    for (name, value) in [
        ("width", &width),
        ("height", &height),
        ("imageLeft", &int(0)),
        ("imageTop", &int(0)),
        ("imageWidth", &width),
        ("imageHeight", &height),
        ("width", &width),
        ("height", &height),
    ] {
        target.set(name, value.clone())?;
    }
    screen.show_image(image)
}

pub fn register(global: &Object) {
    macro_rules! number {
        ($psd:ident => $value:expr) => {
            |call| {
                let file: Rc<PsdFile> = call.native()?;
                let psd = file.psd.borrow();
                Ok(psd.as_ref().map_or(int(0), |$psd| $value))
            }
        };
    }
    let mut class = ClassBuilder::new("PSD", |object| object.attach(Rc::new(PsdFile::default())));
    for (name, value) in COLOR_MODES {
        class = class.constant(&format!("color_mode_{name}"), value);
    }
    for (value, (name, ..)) in (0i64..).zip(BLENDS) {
        class = class.constant(&format!("blend_mode_{name}"), value);
    }
    for (value, name) in (0i64..).zip(LAYER_KINDS) {
        class = class.constant(&format!("layer_type_{name}"), value);
    }
    class = class
        .constructor(|_| Ok(Value::Void))
        .method("load", load)
        .method("loadOctet", load_octet)
        .method("clear", |call| {
            call.native::<PsdFile>()?.replace(None, None);
            Ok(Value::Void)
        })
        .method("assignAutoIds", assign_ids)
        .getter("width", number!(psd => int(psd.width)))
        .getter("height", number!(psd => int(psd.height)))
        .getter("channels", number!(psd => int(psd.channels)))
        .getter("depth", number!(psd => int(psd.depth)))
        .getter("color_mode", number!(psd => int(psd.mode as i64)))
        .getter("layer_count", number!(psd => int(psd.layers.len() as i64)))
        .getter("hresolution", number!(psd => psd.resolution.0.into()))
        .getter("vresolution", number!(psd => psd.resolution.1.into()))
        .getter("merged_alpha", number!(psd => int(psd.has_merged_alpha)));
    for add in [
        info::register,
        describe::register,
        text::register,
        edit::register,
        draw::register,
        path::register,
    ] {
        class = add(class);
    }
    class.register(global);
}
