//! `Font` クラス。

use std::{cell::RefCell, rc::Rc};

use krkrz_tjs2::{Call, ClassBuilder, Native, Object, Result, Value};

use super::rect::new_rect;
use crate::{
    dialog,
    engine::engine,
    font::{Filter, Font, FontSpec},
};

/// `Font` クラス。レイヤーから得たものは、レイヤーと設定を共有する。
#[derive(Default)]
pub struct ScriptFont(RefCell<Rc<RefCell<FontSpec>>>);

impl Native for ScriptFont {}

impl ScriptFont {
    pub fn share(&self, spec: Rc<RefCell<FontSpec>>) {
        self.0.replace(spec);
    }

    pub fn spec(&self) -> FontSpec {
        self.0.borrow().borrow().clone()
    }

    fn open(&self) -> Rc<Font> {
        engine().fonts.open(&self.0.borrow().borrow())
    }
}

fn this(call: &Call) -> Result<Rc<ScriptFont>> {
    call.native()
}

/// 傾きを考えに入れた、文字の幅と高さの成分。
fn rotated(call: &Call, component: fn(f64, f64, f64, f64) -> f64) -> Result<Value> {
    let this = this(call)?;
    let (width, height) = this.open().text_size(call.arg(0).string()?.units());
    let (sin, cos) = (f64::from(this.spec().angle) / 10.0).to_radians().sin_cos();
    Ok(component(f64::from(width), f64::from(height), sin, cos).into())
}

macro_rules! fields {
    ($builder:expr, { $($name:literal => $field:ident),* $(,)? }) => {
        $builder$(.property(
            $name,
            |call| Ok(this(call)?.spec().$field.into()),
            |call| {
                this(call)?.0.borrow().borrow_mut().$field = call.get(0)?;
                Ok(Value::Void)
            },
        ))*
    };
}

pub fn register(global: &Object) {
    let builder = ClassBuilder::new("Font", |object| object.attach(Rc::new(ScriptFont::default())))
        .constructor(|_| Ok(Value::Void))
        .method("getTextWidth", |call| {
            Ok(this(call)?
                .open()
                .text_size(call.arg(0).string()?.units())
                .0
                .into())
        })
        .method("getTextHeight", |call| {
            Ok(this(call)?.open().text_size(&[]).1.into())
        })
        .method("getEscWidthX", |call| {
            rotated(call, |width, _, _, cos| cos * width)
        })
        .method("getEscWidthY", |call| {
            rotated(call, |width, _, sin, _| sin * -width)
        })
        .method("getEscHeightX", |call| {
            rotated(call, |_, height, sin, _| sin * height)
        })
        .method("getEscHeightY", |call| {
            rotated(call, |_, height, _, cos| cos * height)
        })
        .method("getGlyphDrawRect", |call| {
            new_rect(this(call)?.open().text_bounds(call.arg(0).string()?.units()))
        })
        .method("getList", |_| {
            Ok(Object::array(engine().fonts.names().into_iter().map(Value::from).collect()).into())
        })
        .method("doUserSelect", |call| {
            call.require(4)?;
            let font = this(call)?;
            let (caption, prompt, sample) = (
                call.get::<String>(1)?,
                call.get::<String>(2)?,
                call.get::<String>(3)?,
            );
            let names = engine().fonts.names_for(Filter::from_flags(call.get(0)?));
            let current = font.spec().face;
            let face = dialog::choose_font(names, &current, &caption, &prompt, &sample);
            Ok(face
                .map(|face| font.0.borrow().borrow_mut().face = face)
                .is_some()
                .into())
        })
        .method("mapPrerenderedFont", |call| {
            let engine = engine();
            let bytes = engine.storage.borrow_mut().read(&call.get::<String>(0)?)?;
            engine.fonts.map_prerendered(&this(call)?.spec(), bytes)?;
            Ok(Value::Void)
        })
        .method("unmapPrerenderedFont", |call| {
            engine().fonts.unmap_prerendered(&this(call)?.spec());
            Ok(Value::Void)
        })
        .static_property("rasterizer", |_| Ok(0.into()), Some(|_| Ok(Value::Void)));
    fields!(builder, {
        "face" => face,
        "height" => height,
        "bold" => bold,
        "italic" => italic,
        "strikeout" => strikeout,
        "underline" => underline,
        "angle" => angle,
        "faceIsFileName" => is_file,
    })
    .register(global);
}
