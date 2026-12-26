//! `windowEx.dll`。多くはスクリプトで足り、ウィンドウの操作とマウスの位置だけを受け持つ。

use std::rc::Rc;

use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use super::run_script;
use crate::{
    engine::engine,
    native::{layer::layer_of, window::Window},
    platform::WindowChange,
};

/// `Window._…(ウィンドウ, 値)` の、最初の引数。
fn window(call: &Call) -> Result<Rc<Window>> {
    let window = call.arg(0).as_object().and_then(Object::native);
    window.ok_or_else(|| Error::message("ウィンドウではありません"))
}

/// レイヤーの今の画像を、画面の代わりに見せる。レイヤーがなければ元に戻す。
fn cover(call: &Call) -> Result<Value> {
    if window(call)?.is_main() {
        let layer = call
            .arg(1)
            .as_object()
            .map(|_| layer_of(call.arg(1)))
            .transpose()?;
        engine().windows.set_cover(layer.and_then(|layer| layer.image()));
    }
    Ok(Value::Void)
}

pub fn register(global: &Object) -> Result<()> {
    run_script(include_str!("../scripts/window_ex.tjs"), "window_ex.tjs")?;
    ClassBuilder::extend(global, "Window")
        .static_method("_minimize", |call| {
            window(call)?.change(WindowChange::Minimized);
            Ok(Value::Void)
        })
        .static_method("_setResizable", |call| {
            window(call)?.change(WindowChange::Resizable(call.arg(1).truthy()));
            Ok(Value::Void)
        })
        .static_method("_cover", cover);
    ClassBuilder::extend(global, "System").static_method("getCursorPos", |_| {
        let (x, y) = engine().windows.cursor_on_screen();
        let position = Object::dictionary();
        position.define("x", x.into());
        position.define("y", y.into());
        Ok(Value::from(position))
    });
    Ok(())
}
