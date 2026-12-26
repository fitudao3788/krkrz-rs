//! `menu.dll`。項目の管理はスクリプトで行い、表示して選んでもらうところを受け持つ。

use krkrz_tjs2::{Call, ClassBuilder, Object, Result, Value};

use super::run_script;
use crate::{
    engine::engine,
    menu::{Entry, Start, track},
};

pub fn register(global: &Object) -> Result<()> {
    run_script(include_str!("../scripts/menu.tjs"), "menu.tjs")?;
    ClassBuilder::extend(global, "MenuItem")
        .static_method("track", track_popup)
        .static_method("markChanged", |_| {
            engine().windows.menu_bar.mark_changed();
            Ok(Value::Void)
        })
        .static_method("isPointed", |_| Ok(engine().windows.is_on_menu_bar().into()));
    Ok(())
}

/// `track(項目の配列)` で、マウスの位置にメニューを開き、選ばれた項目か void を返す。
fn track_popup(call: &Call) -> Result<Value> {
    call.require(1)?;
    let entries = Entry::list(call.arg(0))?;
    let position = engine().platform.cursor_position();
    Ok(track(&entries, Start::Popup(position)).unwrap_or(Value::Void))
}
