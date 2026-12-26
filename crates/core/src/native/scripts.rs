//! `Scripts` クラス。スクリプトの実行と読み込み。

use krkrz_tjs2::{Call, ClassBuilder, Object, Result, Value};

use crate::engine::engine;

/// 実行するときの `this`。
fn context(call: &Call, index: usize) -> Option<Object> {
    call.given(index).and_then(Value::as_object).cloned()
}

/// スクリプトの名前と、その前にある行の数。
fn place(call: &Call) -> Result<(String, usize)> {
    Ok((call.get(1)?, call.get_or(2, 0)?))
}

pub fn register(global: &Object) {
    ClassBuilder::new("Scripts", |_| {})
        .static_method("execStorage", |call| {
            call.require(1)?;
            engine().execute_storage(
                &call.get::<String>(0)?,
                &call.get_or::<String>(1, String::new())?,
                context(call, 2).as_ref(),
            )
        })
        .static_method("evalStorage", |call| {
            call.require(1)?;
            engine().evaluate_storage(
                &call.get::<String>(0)?,
                &call.get_or::<String>(1, String::new())?,
                context(call, 2).as_ref(),
            )
        })
        .static_method("exec", |call| {
            call.require(1)?;
            let (name, lines_before) = place(call)?;
            krkrz_tjs2::execute_from(
                call.arg(0).string()?.units(),
                &name,
                lines_before,
                context(call, 3).as_ref(),
            )
        })
        .static_method("eval", |call| {
            call.require(1)?;
            let (name, lines_before) = place(call)?;
            krkrz_tjs2::evaluate_from(
                &call.arg(0).string()?,
                &name,
                lines_before,
                context(call, 3).as_ref(),
            )
        })
        .static_method("compileStorage", |call| {
            call.require(2)?;
            let engine = engine();
            let program = engine.load(&call.get::<String>(0)?, "", call.arg(4).truthy())?;
            let bytes = krkrz_tjs2::write_program(&program, call.arg(3).truthy())?;
            engine
                .storage
                .borrow_mut()
                .write(&call.get::<String>(1)?, &bytes)?;
            Ok(Value::Void)
        })
        // 処理系の内部を調べるためのもの。仕組みが違うので、出すものがない。
        .static_method("dump", |_| Ok(Value::Void))
        .static_method("dumpStringHeap", |_| Ok(Value::Void))
        .static_method("getTraceString", |call| {
            Ok(krkrz_tjs2::trace(call.get_or(0, 0)?).into())
        })
        .static_method("setCallMissing", |call| {
            if let Some(object) = call.arg(0).as_object() {
                object.set_call_missing(true);
            }
            Ok(Value::Void)
        })
        .static_method("getClassNames", |call| {
            let names = call
                .arg(0)
                .as_object()
                .map(Object::class_names)
                .unwrap_or_default();
            Ok(Object::array(names.into_iter().map(Value::from).collect()).into())
        })
        .static_property(
            "textEncoding",
            |_| Ok(crate::text::default_encoding().into()),
            Some(|call| {
                crate::text::set_default_encoding(&call.get::<String>(0)?)?;
                Ok(Value::Void)
            }),
        )
        .register(global);
}
