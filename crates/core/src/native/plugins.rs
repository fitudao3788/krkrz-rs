use krkrz_tjs2::{Call, ClassBuilder, Object, Result, Value};

use crate::{engine::engine, plugins, storage};

fn plugin_name(call: &Call) -> Result<String> {
    call.require(1)?;
    Ok(storage::without_extension(&call.get::<String>(0)?).to_lowercase())
}

pub fn register(global: &Object) {
    ClassBuilder::new("Plugins", |_| {})
        .static_method("link", |call| {
            let name = plugin_name(call)?;
            let engine = engine();
            if engine.plugins.borrow().contains(&name) {
                return Ok(Value::Void);
            }
            plugins::link(&name)?;
            engine.plugins.borrow_mut().push(name);
            Ok(Value::Void)
        })
        .static_method("unlink", |_| Ok(true.into()))
        .static_method("getList", |_| {
            let names = engine()
                .plugins
                .borrow()
                .iter()
                .map(|name| format!("{name}.dll").into())
                .collect();
            Ok(Object::array(names).into())
        })
        .register(global);
}
