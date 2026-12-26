//! `Rect` クラス。

use std::{cell::Cell, rc::Rc};

use krkrz_graphics::Rect;
use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value};

#[derive(Default)]
struct ScriptRect(Cell<Rect>);

impl Native for ScriptRect {}

fn this(call: &Call) -> Result<Rc<ScriptRect>> {
    call.native()
}

/// スクリプトの `Rect` が表す範囲。
pub fn rect_of(value: &Value) -> Result<Rect> {
    let object = value.as_object().and_then(Object::native::<ScriptRect>);
    object
        .map(|rect| rect.0.get())
        .ok_or_else(|| Error::message("Rect クラスのオブジェクトを指定してください"))
}

fn other(call: &Call) -> Result<Rect> {
    rect_of(call.arg(0))
}

/// スクリプトの `Rect` を作る。
pub fn new_rect(area: Rect) -> Result<Value> {
    let class = krkrz_tjs2::global().get("Rect")?;
    class.object()?.create(&[
        area.left.into(),
        area.top.into(),
        area.right.into(),
        area.bottom.into(),
    ])
}

/// 左、上、右、下を指定する。
fn set_edges(call: &Call) -> Result<Value> {
    if call.arg(0).as_object().is_some() {
        this(call)?.0.set(other(call)?);
    } else if !call.args.is_empty() {
        call.require(4)?;
        let area = Rect {
            left: call.get(0)?,
            top: call.get(1)?,
            right: call.get(2)?,
            bottom: call.get(3)?,
        };
        this(call)?.0.set(area);
    }
    Ok(Value::Void)
}

macro_rules! edges {
    ($builder:expr, { $($name:literal => $get:expr, $set:expr;)* }) => {
        $builder$(.property(
            $name,
            |call| {
                let get: fn(Rect) -> i32 = $get;
                Ok(get(this(call)?.0.get()).into())
            },
            |call| {
                let set: fn(&mut Rect, i32) = $set;
                let this = this(call)?;
                let mut area = this.0.get();
                set(&mut area, call.get(0)?);
                this.0.set(area);
                Ok(Value::Void)
            },
        ))*
    };
}

pub fn register(global: &Object) {
    let builder = ClassBuilder::new("Rect", |object| object.attach(Rc::new(ScriptRect::default())))
        .constructor(set_edges)
        .method("set", set_edges)
        .method("setOffset", |call| {
            let this = this(call)?;
            let area = this.0.get();
            this.0
                .set(Rect::new(call.get(0)?, call.get(1)?, area.width(), area.height()));
            Ok(Value::Void)
        })
        .method("addOffset", |call| {
            let this = this(call)?;
            this.0.set(this.0.get().offset(call.get(0)?, call.get(1)?));
            Ok(Value::Void)
        })
        .method("setSize", |call| {
            let this = this(call)?;
            let area = this.0.get();
            this.0
                .set(Rect::new(area.left, area.top, call.get(0)?, call.get(1)?));
            Ok(Value::Void)
        })
        .method("clear", |call| {
            this(call)?.0.set(Rect::default());
            Ok(Value::Void)
        })
        .method("isEmpty", |call| Ok(this(call)?.0.get().is_empty().into()))
        .method("clip", |call| {
            let this = this(call)?;
            let common = this.0.get().intersect(&other(call)?);
            if common.is_empty() {
                return Ok(false.into());
            }
            this.0.set(common);
            Ok(true.into())
        })
        .method("union", |call| {
            let this = this(call)?;
            this.0.set(this.0.get().union(&other(call)?));
            Ok(Value::Void)
        })
        .method("intersects", |call| {
            Ok((!this(call)?.0.get().intersect(&other(call)?).is_empty()).into())
        })
        .method("included", |call| {
            Ok(other(call)?.contains_rect(&this(call)?.0.get()).into())
        })
        .method("includedPos", |call| {
            Ok(this(call)?.0.get().contains(call.get(0)?, call.get(1)?).into())
        })
        // 原作では構造体の番地。DLL に渡すためのもので、ここでは使い道がない。
        .getter("nativeArray", |_| Ok(0.into()))
        .method("equal", |call| Ok((this(call)?.0.get() == other(call)?).into()));
    edges!(builder, {
        "left" => |area| area.left, |area, value| area.left = value;
        "top" => |area| area.top, |area, value| area.top = value;
        "right" => |area| area.right, |area, value| area.right = value;
        "bottom" => |area| area.bottom, |area, value| area.bottom = value;
        "width" => |area| area.width(), |area, value| area.right = area.left + value;
        "height" => |area| area.height(), |area, value| area.bottom = area.top + value;
    })
    .register(global);
}
