//! `win32ole.dll` のうち、文章の読み上げに使う部分。

use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use super::run_script;
use crate::{engine::engine, platform::Voice};

/// `%[id, name, language]` の配列。初めのものが、標準の声。
fn voices(_: &Call) -> Result<Value> {
    let describe = |voice: Voice| {
        let fields = Object::dictionary();
        fields.define("id", voice.id.into());
        fields.define("name", voice.name.into());
        fields.define("language", voice.language.into());
        Value::from(fields)
    };
    let voices = engine().platform.voices();
    Ok(Object::array(voices.into_iter().map(describe).collect()).into())
}

/// `save(声, 文章, XML かどうか, ファイル)`
fn save(call: &Call) -> Result<Value> {
    call.require(4)?;
    let (voice, text, file) = (
        call.get::<String>(0)?,
        call.get::<String>(1)?,
        call.get::<String>(3)?,
    );
    let engine = engine();
    let speech = engine.platform.speak(&voice, &text, call.arg(2).truthy());
    engine
        .storage
        .borrow_mut()
        .write(&file, &speech.map_err(Error::message)?)?;
    Ok(Value::Void)
}

pub fn register(global: &Object) -> Result<()> {
    ClassBuilder::extend(global, "WIN32OLE__Speech")
        .static_method("voices", voices)
        .static_method("save", save);
    run_script(include_str!("../scripts/win32_ole.tjs"), "win32_ole.tjs")
}
