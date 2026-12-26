//! `Bitmap` クラス。

use std::{cell::RefCell, rc::Rc};

use krkrz_graphics::Bitmap;
use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value};

use crate::{engine::engine, image_file, images::NO_COLOR_KEY};

/// 表示とは関係のない画像を持つ `Bitmap` クラス。
pub struct ScriptBitmap(RefCell<Bitmap>);

impl Native for ScriptBitmap {}

impl ScriptBitmap {
    pub fn image(&self) -> Bitmap {
        self.0.borrow().clone()
    }

    /// 描いている間、共有せずに画像を預かる。
    pub fn take(&self) -> Bitmap {
        self.0.replace(Bitmap::new(0, 0, 0))
    }

    pub fn replace(&self, image: Bitmap) {
        self.0.replace(image);
    }
}

fn this(call: &Call) -> Result<Rc<ScriptBitmap>> {
    call.native()
}

fn load(call: &Call) -> Result<Value> {
    let color_key = call.get_or::<i64>(1, i64::from(NO_COLOR_KEY))? as u32;
    let image = engine().images.load(&call.get::<String>(0)?, color_key)?;
    this(call)?.replace(image.bitmap().clone());
    let tags = Object::dictionary();
    image
        .tags
        .iter()
        .for_each(|(name, value)| tags.define(name, value.as_str().into()));
    Ok(tags.into())
}

fn set_pixel(call: &Call, change: impl FnOnce(u32) -> u32) -> Result<Value> {
    let (x, y) = (call.get(0)?, call.get(1)?);
    let this = this(call)?;
    let mut image = this.0.borrow_mut();
    let pixel = image
        .get(x, y)
        .ok_or_else(|| Error::message("画像の範囲の外です"))?;
    image.set(x, y, change(pixel));
    Ok(Value::Void)
}

pub fn register(global: &Object) {
    ClassBuilder::new("Bitmap", |object| {
        object.attach(Rc::new(ScriptBitmap(RefCell::new(Bitmap::new(1, 1, 0)))))
    })
    .constructor(|call| {
        if call.args.len() >= 2 {
            this(call)?.replace(Bitmap::new(call.get(0)?, call.get(1)?, 0));
        } else if call.given(0).is_some() {
            load(call)?;
        }
        Ok(Value::Void)
    })
    .method("load", load)
    .method("loadAsync", |call| {
        // 読み込みは速いため、待たせずに済ませて完了だけを後から知らせる。
        let tags = load(call)?;
        let args = vec![tags, false.into(), 0.into(), "".into()];
        engine()
            .events
            .post(call.this()?, "onLoaded", args, Default::default());
        Ok(Value::Void)
    })
    .method("onLoaded", |_| Ok(Value::Void))
    .method("save", |call| image_file::save(&this(call)?.image(), call))
    .static_method("loadHeader", |call| image_file::header(&call.get::<String>(0)?))
    .static_method("getSaveOption", |call| {
        image_file::save_options(&call.get::<String>(0)?)
    })
    // 画素の番地は、DLL に渡すためのもの。ここでは使い道がないので、1 行の長さだけを返す。
    .getter("buffer", |_| Ok(0.into()))
    .getter("bufferForWrite", |_| Ok(0.into()))
    .getter("bufferPitch", |call| {
        Ok((this(call)?.0.borrow().width() * 4).into())
    })
    .method("setSize", |call| {
        this(call)?.0.borrow_mut().resize(call.get(0)?, call.get(1)?, 0);
        Ok(Value::Void)
    })
    .method("copyFrom", |call| {
        let source = call
            .arg(0)
            .as_object()
            .and_then(Object::native::<ScriptBitmap>)
            .ok_or(Error::InvalidObject)?;
        this(call)?.replace(source.image());
        Ok(Value::Void)
    })
    .method("independ", |_| Ok(Value::Void))
    .method("getPixel", |call| {
        Ok((this(call)?
            .0
            .borrow()
            .get(call.get(0)?, call.get(1)?)
            .unwrap_or(0)
            & 0x00ff_ffff)
            .into())
    })
    .method("setPixel", |call| {
        let color = call.get::<i64>(2)? as u32 & 0x00ff_ffff;
        set_pixel(call, |pixel| pixel & 0xff00_0000 | color)
    })
    .method("getMaskPixel", |call| {
        Ok((this(call)?
            .0
            .borrow()
            .get(call.get(0)?, call.get(1)?)
            .unwrap_or(0)
            >> 24)
            .into())
    })
    .method("setMaskPixel", |call| {
        let alpha = (call.get::<i64>(2)? as u32) << 24;
        set_pixel(call, |pixel| pixel & 0x00ff_ffff | alpha)
    })
    .getter("loading", |_| Ok(false.into()))
    .property(
        "width",
        |call| Ok(this(call)?.0.borrow().width().into()),
        |call| {
            let this = this(call)?;
            let height = this.0.borrow().height();
            this.0.borrow_mut().resize(call.get(0)?, height, 0);
            Ok(Value::Void)
        },
    )
    .property(
        "height",
        |call| Ok(this(call)?.0.borrow().height().into()),
        |call| {
            let this = this(call)?;
            let width = this.0.borrow().width();
            this.0.borrow_mut().resize(width, call.get(0)?, 0);
            Ok(Value::Void)
        },
    )
    .register(global);
}
