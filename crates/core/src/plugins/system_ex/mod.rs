//! `systemEx.dll`。

mod known_folders;

use std::{cell::RefCell, collections::HashMap, fmt::Write};

use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use crate::{
    dialog,
    engine::engine,
    native::{storages::local_name, system::os_build},
    platform::Question,
    registry::{self, Data},
    storage::USER_ROOT,
    text,
};

thread_local! {
    /// スクリプトが変えた環境変数。
    static CHANGED: RefCell<HashMap<String, String>> = RefCell::default();
}

fn environment(name: &str) -> Option<String> {
    CHANGED
        .with_borrow(|changed| changed.get(name).cloned())
        .or_else(|| std::env::var(name).ok())
}

/// `%名前%` を値に置き換える。値のないものは、そのまま残す。
fn expand(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('%') {
        result.push_str(before);
        let found = after
            .split_once('%')
            .and_then(|(name, after)| Some((environment(name)?, after)));
        match found {
            Some((value, after)) => {
                result.push_str(&value);
                rest = after;
            }
            None => {
                result.push('%');
                rest = after;
            }
        }
    }
    result + rest
}

fn write_environment(call: &Call) -> Result<Value> {
    let name: String = call.get(0)?;
    let previous = environment(&name);
    let value: String = call.get(1)?;
    CHANGED.with_borrow_mut(|changed| changed.insert(name, value));
    Ok(previous.map_or(Value::Void, |value| value.as_str().into()))
}

/// 起動するプログラムにも渡す、変えた環境変数。
pub fn changed_environment() -> HashMap<String, String> {
    CHANGED.with_borrow(Clone::clone)
}

fn write_registry(call: &Call) -> Result<Value> {
    call.require(2)?;
    let data = match call.arg(1) {
        Value::String(text) => Data::Text(text.to_string()),
        Value::Integer(number) => Data::Number(*number as u32),
        _ => return Ok(Value::Void),
    };
    registry::write(&call.get::<String>(0)?, data)?;
    Ok(Value::Void)
}

fn os_version(_: &Call) -> Result<Value> {
    const WINDOWS_NT: i64 = 2;
    const SINGLE_USER: i64 = 0x100;
    const WORKSTATION: i64 = 1;
    let version = Object::dictionary();
    for (name, value) in [
        ("major", 10),
        ("minor", 0),
        ("build", os_build()),
        ("platform", WINDOWS_NT),
        ("spmajor", 0),
        ("spminor", 0),
        ("suite", SINGLE_USER),
        ("type", WORKSTATION),
    ] {
        version.define(name, value.into());
    }
    version.define("servicepack", "".into());
    Ok(version.into())
}

/// 引数は、名前か GUID と、フォルダーがないときの扱い。
fn known_folder(call: &Call) -> Result<Value> {
    const CREATE: i64 = 0x8000;
    call.require(1)?;
    let location = match call.arg(0) {
        Value::Octet(guid) => {
            let guid = <[u8; 16]>::try_from(&guid[..]).map_err(|_| Error::InvalidParameter)?;
            known_folders::by_guid(guid)
        }
        name => {
            let name = name.string()?.to_string();
            let location = known_folders::by_name(&name);
            if location.is_none() {
                engine().log(&format!("不明なフォルダー: {name}"));
            }
            location
        }
    };
    let Some(location) = location else {
        return Ok(Value::Void);
    };
    let name = format!("{USER_ROOT}{location}");
    if call.get_or::<i64>(1, 0)? & CREATE != 0 {
        engine().storage.borrow_mut().create_folder(&name)?;
    }
    Ok(local_name(&name).into())
}

/// 2 つ目の引数が 0 なら、UTF-8 ではなく Shift_JIS で表す。
fn encode_url(call: &Call) -> Result<Value> {
    call.require(1)?;
    let text = call.arg(0).string()?;
    let bytes = if call.get_or(1, true)? {
        text.to_string().into_bytes()
    } else {
        text::encode_shift_jis(text.units())
    };
    let mut encoded = String::new();
    for byte in bytes {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(byte.into());
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    Ok(encoded.as_str().into())
}

fn decode_url(call: &Call) -> Result<Value> {
    call.require(1)?;
    let text = call.get::<String>(0)?;
    let mut bytes = Vec::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character == '%' {
            let digits: String = characters.by_ref().take(2).collect();
            bytes.push(u8::from_str_radix(&digits, 16).map_err(|_| Error::InvalidParameter)?);
        } else {
            bytes.push(u8::try_from(character).map_err(|_| Error::InvalidParameter)?);
        }
    }
    Ok(if call.get_or(1, true)? {
        String::from_utf8_lossy(&bytes).as_ref().into()
    } else {
        krkrz_tjs2::Str::from_units(text::decode_shift_jis(&bytes)).into()
    })
}

pub fn register(global: &Object) {
    ClassBuilder::extend(global, "System")
        .static_method("writeRegValue", write_registry)
        .static_method("urlencode", encode_url)
        .static_method("urldecode", decode_url)
        .static_method("readEnvValue", |call| {
            let value = environment(&call.get::<String>(0)?);
            Ok(value.map_or(Value::Void, |value| value.as_str().into()))
        })
        .static_method("writeEnvValue", write_environment)
        .static_method("expandEnvString", |call| {
            Ok(expand(&call.get::<String>(0)?).as_str().into())
        })
        .static_method("getAboutString", |_| Ok("krkrz-rs".into()))
        .static_method("confirm", |call| {
            call.require(1)?;
            let caption = call.get_or(1, String::new())?;
            Ok(dialog::ask(Question::YesNo, &call.get::<String>(0)?, &caption).into())
        })
        .static_method("waitForAppLock", |_| Ok(true.into()))
        .static_method("setDpiAwareness", |_| Ok(0.into()))
        .static_method("getOSVersion", os_version)
        .static_method("getKnownFolderPath", known_folder)
        .static_method("handleApplicationMessage", |_| {
            engine().step();
            Ok(Value::Void)
        })
        .static_method("processApplicationMessages", |_| {
            while !engine().is_terminating() {
                engine().step();
            }
            Ok(Value::Void)
        })
        // DLL は OS に読ませないので、何もしない。
        .static_method("setDefaultDllDirectories", |_| Ok(false.into()))
        .static_method("addDllDirectory", |_| Ok(0.into()))
        .static_method("removeDllDirectory", |_| Ok(false.into()))
        .constant("llsApplicationDir", 0x200)
        .constant("llsDefaultDirs", 0x1000)
        .constant("llsSystem32", 0x800)
        .constant("llsUserDirs", 0x400)
        .constant("dacUnaware", -1)
        .constant("dacSystemAware", -2)
        .constant("dacPerMonitorAware", -3)
        .constant("dacPerMonitorAwareV2", -4)
        .constant("dacUnawareGdiScaled", -5);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_known_names() {
        CHANGED.with_borrow_mut(|changed| changed.insert("krkrz_test".into(), "値".into()));
        assert_eq!(expand("a%krkrz_test%b"), "a値b");
        assert_eq!(expand("50% %krkrz_none% %krkrz_test%"), "50% %krkrz_none% 値");
    }
}
