use krkrz_tjs2::{ClassBuilder, Object, Value};

use crate::engine::engine;

const TEXT: i64 = 1;

pub fn register(global: &Object) {
    ClassBuilder::new("Clipboard", |_| {})
        .constructor(|_| Ok(Value::Void))
        .static_method("hasFormat", |call| {
            call.require(1)?;
            Ok((call.get::<i64>(0)? == TEXT && engine().platform.clipboard_text().is_some()).into())
        })
        .static_property(
            "asText",
            |_| {
                Ok(engine()
                    .platform
                    .clipboard_text()
                    .map_or(Value::Void, |text| text.as_str().into()))
            },
            Some(|call| {
                engine().platform.set_clipboard_text(&call.get::<String>(0)?);
                Ok(Value::Void)
            }),
        )
        .register(global);
}
