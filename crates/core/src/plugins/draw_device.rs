//! `drawdeviceD3DZ.dll` のうち、通常の描画でも使う機能。
//!
//! `DrawDeviceD3D` クラスは定義しない。

use std::rc::Rc;

use krkrz_graphics::Bitmap;
use krkrz_tjs2::{Call, ClassBuilder, Object, Result, Value};

use crate::{
    engine::engine,
    native::layer::{Layer, Stretch},
};

fn layers() -> Vec<Rc<Layer>> {
    engine()
        .windows
        .main()
        .map_or(Vec::new(), |window| window.layers())
}

fn change(call: &Call, operation: impl FnOnce(&mut Stretch, f64)) -> Result<Value> {
    let layer: Rc<Layer> = call.native()?;
    let mut stretch = layer.screen_stretch();
    operation(&mut stretch, call.get(0)?);
    layer.set_screen_stretch(stretch);
    Ok(Value::Void)
}

fn read(call: &Call, operation: impl FnOnce(Stretch) -> f64) -> Result<Value> {
    Ok(operation(call.native::<Layer>()?.screen_stretch()).into())
}

/// 奥からの順番の範囲で選んだレイヤーだけを、指定の色の上に描く。
fn capture(call: &Call) -> Result<Value> {
    call.require(5)?;
    let target: Rc<Layer> = crate::native::layer::layer_of(call.arg(0))?;
    let (first, last, color) = (
        call.get::<i64>(1)?,
        call.get::<i64>(2)?,
        call.get::<i64>(4)? as u32,
    );
    let layers = layers();
    let Some((width, height)) = layers.first().map(|primary| primary.size()) else {
        return Ok(Value::Void);
    };
    let mut image = Bitmap::new(width, height, color);
    for (_, layer) in layers
        .iter()
        .enumerate()
        .filter(|(index, _)| (first..=last).contains(&(*index as i64)))
    {
        layer.draw_alone(&mut image);
    }
    target.show_image(&image)?;
    Ok(Value::Void)
}

pub fn register(global: &Object) -> Result<()> {
    ClassBuilder::extend(global.get("Window")?.object()?, "BasicDrawDevice")
        .getter("children", |_| {
            Ok(Object::array(layers().iter().map(|layer| layer.owner_value()).collect()).into())
        })
        .method("captureEx", capture);
    global.define("DefaultD3DMode", 1.into());
    ClassBuilder::extend(global, "Layer")
        .getter("frontIndex", |call| {
            let own: Rc<Layer> = call.native()?;
            Ok(layers()
                .iter()
                .position(|layer| Rc::ptr_eq(layer, &own))
                .map_or(-1, |index| index as i64)
                .into())
        })
        .property(
            "stretchScaleX",
            |call| read(call, |stretch| stretch.scale.0),
            |call| change(call, |stretch, value| stretch.scale.0 = value),
        )
        .property(
            "stretchScaleY",
            |call| read(call, |stretch| stretch.scale.1),
            |call| change(call, |stretch, value| stretch.scale.1 = value),
        )
        .property(
            "offsetX",
            |call| read(call, |stretch| stretch.offset.0),
            |call| change(call, |stretch, value| stretch.offset.0 = value),
        )
        .property(
            "offsetY",
            |call| read(call, |stretch| stretch.offset.1),
            |call| change(call, |stretch, value| stretch.offset.1 = value),
        );
    Ok(())
}
