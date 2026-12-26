//! `Debug` クラス。ログの出力と、その受け取り先。

use krkrz_tjs2::{Call, ClassBuilder, Object, Result, Value, call_value, global};

use crate::engine::engine;

const DEFAULT_LINES: usize = 100;

fn log(call: &Call, is_important: bool) -> Result<Value> {
    let words = call
        .args
        .iter()
        .map(Value::to_display)
        .collect::<Vec<_>>()
        .join(", ");
    if is_important {
        engine().log_important(&words);
    } else {
        engine().log(&words);
    }
    let handlers = global().get("Debug")?.object()?.slot(&"loggingHandlers".into());
    if let Some(handlers) = handlers
        .as_ref()
        .and_then(Value::as_object)
        .and_then(Object::items)
    {
        let handlers = handlers.borrow().clone();
        for handler in handlers {
            call_value(&handler, None, &[words.as_str().into()])?;
        }
    }
    Ok(Value::Void)
}

/// ログを受け取る関数の一覧に、`method` を行う。
fn change_handlers(call: &Call, method: &str) -> Result<Value> {
    let handlers = global().get("Debug")?.object()?.get("loggingHandlers")?;
    handlers.object()?.call(method, &[call.arg(0).clone()])
}

pub fn register(global: &Object) {
    let class = ClassBuilder::new("Debug", |_| {})
        .static_method("message", |call| log(call, false))
        .static_method("notice", |call| log(call, true))
        .static_method("startLogToFile", |call| {
            engine().start_log_file(call.arg(0).truthy());
            Ok(Value::Void)
        })
        .static_method("logAsError", |_| {
            engine().log_error();
            Ok(Value::Void)
        })
        .static_method("addLoggingHandler", |call| change_handlers(call, "add"))
        .static_method("removeLoggingHandler", |call| change_handlers(call, "remove"))
        .static_method("getLastLog", |call| {
            Ok(engine().log.last(call.get_or(0, DEFAULT_LINES)?).into())
        })
        .static_property(
            "logLocation",
            |_| {
                let engine = engine();
                let location = engine.log.location.borrow().clone();
                Ok(location.unwrap_or_else(|| engine.data_path()).into())
            },
            Some(|call| {
                engine().log.location.replace(Some(call.get(0)?));
                Ok(Value::Void)
            }),
        )
        .static_property(
            "logToFileOnError",
            |_| Ok(engine().log.starts_on_error.get().into()),
            Some(|call| {
                engine().log.starts_on_error.set(call.get(0)?);
                Ok(Value::Void)
            }),
        )
        .static_property(
            "clearLogFileOnError",
            |_| Ok(engine().log.clears_on_error.get().into()),
            Some(|call| {
                engine().log.clears_on_error.set(call.get(0)?);
                Ok(Value::Void)
            }),
        )
        .register(global);
    class.define("loggingHandlers", Object::array(Vec::new()).into());
}
