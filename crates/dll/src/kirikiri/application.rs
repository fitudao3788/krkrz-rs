//! イベント、ハッシュ、圧縮、キー、版などの、本体の関数。

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io::Read,
    path::Path,
};

use flate2::{Compression, bufread::ZlibDecoder, read::ZlibEncoder};
use krkrz_core::{
    VERSION, engine::engine, events::Priority, text::set_default_encoding, version_information,
};
use krkrz_tjs2::{Error, Result};
use md5::{Digest, Md5};

use super::{
    object,
    value::{self, VALUE_SIZE, assign_text, text, wide},
};
use crate::runtime::{Arguments, HostFunction, state, with};

/// `TVPPostEvent` の指定。
const REMOVE_SAME: u32 = 0x01;
const IMMEDIATE: u32 = 0x02;
const EXCLUSIVE: u32 = 0x20;
const IDLE: u32 = 0x40;

/// 途中のハッシュ値。DLL の持つ状態のアドレスごと。
#[derive(Default)]
struct Hashes(RefCell<HashMap<u32, Md5>>);

#[derive(Default)]
struct TemporaryNames(Cell<u32>);

fn bytes(address: u32, size: u32) -> Vec<u8> {
    with(|runtime| runtime.memory().slice(address, size).unwrap_or_default().to_vec())
}

fn write(address: u32, content: &[u8]) {
    with(|runtime| runtime.memory().write_all(address, content));
}

fn return_text(target: u32, content: &str) -> Result<u64> {
    value::write_text(target, &content.encode_utf16().collect::<Vec<_>>());
    Ok(target.into())
}

fn ignore(_: &mut Arguments) -> Result<u64> {
    Ok(0)
}

fn post_event(a: &mut Arguments) -> Result<u64> {
    let _source = a.long();
    let target = object::find(a.long());
    let name = text(a.long()).to_string();
    let (_tag, flag, count, list) = (a.long(), a.long(), a.long(), a.long());
    let Some(target) = target else { return Ok(0) };
    let values: Vec<_> = (0..count)
        .map(|index| value::load(list + index * VALUE_SIZE))
        .collect();
    if flag & IMMEDIATE != 0 {
        target.call(&name, &values)?;
        return Ok(0);
    }
    let engine = engine();
    if flag & REMOVE_SAME != 0 {
        engine.events.cancel_named(&target, &name);
    }
    let priority = if flag & EXCLUSIVE != 0 {
        Priority::Exclusive
    } else if flag & IDLE != 0 {
        Priority::Idle
    } else {
        Priority::Normal
    };
    engine.events.post(&target, name, values, priority);
    Ok(0)
}

/// 引数は、送り元、送り先、名前、目印。
fn named_events(a: &mut Arguments) -> Option<(krkrz_tjs2::Object, String)> {
    let _source = a.long();
    let target = object::find(a.long());
    let name = text(a.long()).to_string();
    let _tag = a.long();
    Some((target?, name))
}

/// zlib の関数。引数は、書き込み先、その大きさ (入出力)、元、元の大きさ。
fn zlib(a: &mut Arguments, transform: impl Fn(&[u8]) -> std::io::Result<Vec<u8>>) -> Result<u64> {
    const DATA_ERROR: i32 = -3;
    const BUFFER_ERROR: i32 = -5;
    let (target, length, source, size) = (a.long(), a.long(), a.long(), a.long());
    let capacity = with(|runtime| runtime.memory().long(length));
    let status = match transform(&bytes(source, size)) {
        Err(_) => DATA_ERROR,
        Ok(output) if output.len() > capacity as usize => BUFFER_ERROR,
        Ok(output) => {
            write(target, &output);
            with(|runtime| runtime.memory().set_long(length, output.len() as u32));
            0
        }
    };
    Ok(status as u32 as u64)
}

fn compressed(source: &[u8], level: Compression) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    ZlibEncoder::new(source, level).read_to_end(&mut output)?;
    Ok(output)
}

fn is_down(key: u16) -> bool {
    engine().is_key_down(key)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    (
        "void ::TVPPostEvent(iTJSDispatch2 *,iTJSDispatch2 *,ttstr &,tjs_uint32,tjs_uint32,tjs_uint,tTJSVariant *)",
        post_event,
    ),
    (
        "tjs_int ::TVPCancelEvents(iTJSDispatch2 *,iTJSDispatch2 *,const ttstr &,tjs_uint32)",
        |a| {
            Ok(
                named_events(a).map_or(0, |(target, name)| engine().events.cancel_named(&target, &name))
                    as u64,
            )
        },
    ),
    (
        "bool ::TVPAreEventsInQueue(iTJSDispatch2 *,iTJSDispatch2 *,const ttstr &,tjs_uint32)",
        |a| {
            let found =
                named_events(a).is_some_and(|(target, name)| engine().events.count(&target, &name) > 0);
            Ok(found.into())
        },
    ),
    (
        "tjs_int ::TVPCountEventsInQueue(iTJSDispatch2 *,iTJSDispatch2 *,const ttstr &,tjs_uint32)",
        |a| Ok(named_events(a).map_or(0, |(target, name)| engine().events.count(&target, &name)) as u64),
    ),
    (
        "void ::TVPCancelEventsByTag(iTJSDispatch2 *,iTJSDispatch2 *,tjs_uint32)",
        ignore,
    ),
    ("void ::TVPCancelSourceEvents(iTJSDispatch2 *)", |a| {
        if let Some(source) = object::find(a.long()) {
            engine().events.cancel(&source);
        }
        Ok(0)
    }),
    ("void ::TVPSetSystemEventDisabledState(bool)", |a| {
        engine().events.disabled.set(a.flag());
        Ok(0)
    }),
    ("bool ::TVPGetSystemEventDisabledState()", |_| {
        Ok(engine().events.disabled.get().into())
    }),
    ("void ::TVP_md5_init(TVP_md5_state_t *)", |a| {
        state::<Hashes>().0.borrow_mut().insert(a.long(), Md5::new());
        Ok(0)
    }),
    (
        "void ::TVP_md5_append(TVP_md5_state_t *,const tjs_uint8 *,int)",
        |a| {
            let (place, data, size) = (a.long(), a.long(), a.int().max(0) as u32);
            let data = bytes(data, size);
            if let Some(hash) = state::<Hashes>().0.borrow_mut().get_mut(&place) {
                hash.update(&data);
            }
            Ok(0)
        },
    ),
    ("void ::TVP_md5_finish(TVP_md5_state_t *,tjs_uint8 *)", |a| {
        let (place, target) = (a.long(), a.long());
        let hash = state::<Hashes>().0.borrow_mut().remove(&place);
        if let Some(hash) = hash {
            write(target, &hash.finalize());
        }
        Ok(0)
    }),
    (
        "int ::ZLIB_uncompress(unsigned char *,unsigned long *,const unsigned char *,unsigned long)",
        |a| {
            zlib(a, |source| {
                let mut output = Vec::new();
                ZlibDecoder::new(source).read_to_end(&mut output)?;
                Ok(output)
            })
        },
    ),
    (
        "int ::ZLIB_compress(unsigned char *,unsigned long *,const unsigned char *,unsigned long)",
        |a| zlib(a, |source| compressed(source, Compression::default())),
    ),
    (
        "int ::ZLIB_compress2(unsigned char *,unsigned long *,const unsigned char *,unsigned long,int)",
        |a| {
            // 圧縮の強さは、ほかの引数の後にある。
            let mut values = [a.long(), a.long(), a.long(), a.long()].into_iter();
            let level = a.int();
            let [target, length, source, size] = std::array::from_fn(|_| values.next().unwrap_or(0));
            let level = u32::try_from(level).map_or_else(|_| Compression::default(), Compression::new);
            let capacity = with(|runtime| runtime.memory().long(length));
            let output = compressed(&bytes(source, size), level)?;
            if output.len() > capacity as usize {
                return Ok(-5i32 as u32 as u64);
            }
            write(target, &output);
            with(|runtime| runtime.memory().set_long(length, output.len() as u32));
            Ok(0)
        },
    ),
    ("void * ::TVP_realloc(void *,size_t)", |a| {
        let (old, size) = (a.long(), a.long());
        Ok(with(|runtime| runtime.reallocate(old, size)).into())
    }),
    ("bool ::TVPGetAsyncKeyState(tjs_uint,bool)", |a| {
        Ok(is_down(a.long() as u16).into())
    }),
    ("tjs_uint32 ::TVPGetCurrentShiftKeyState()", |_| {
        // Shift、Alt、Ctrl、左、右、中の順。
        let keys = [0x10, 0x12, 0x11, 0x01, 0x02, 0x04];
        let state = (0..)
            .zip(keys)
            .filter(|(_, key)| is_down(*key))
            .fold(0, |state, (bit, _)| state | 1 << bit);
        Ok(state)
    }),
    ("bool ::TVPClipboardHasFormat(tTVPClipboardFormat)", |a| {
        const TEXT: u32 = 1;
        Ok((a.long() == TEXT && engine().platform.clipboard_text().is_some()).into())
    }),
    ("void ::TVPClipboardSetText(const ttstr &)", |a| {
        engine().platform.set_clipboard_text(&text(a.long()).to_string());
        Ok(0)
    }),
    ("bool ::TVPClipboardGetText(ttstr &)", |a| {
        let target = a.long();
        let content = engine().platform.clipboard_text();
        if let Some(content) = &content {
            assign_text(target, &content.encode_utf16().collect::<Vec<_>>());
        }
        Ok(content.is_some().into())
    }),
    ("ttstr ::TVPGetVersionString()", |a| {
        return_text(a.long(), VERSION)
    }),
    ("ttstr ::TVPGetVersionInformation()", |a| {
        return_text(a.long(), &version_information())
    }),
    ("ttstr ::TVPGetAboutString()", |a| {
        return_text(a.long(), &version_information())
    }),
    (
        "bool ::TVPGetFileVersionOf(const wchar_t *,tjs_int &,tjs_int &,tjs_int &,tjs_int &)",
        |a| {
            // 版の情報は読まない。
            let _ = [a.long(), a.long(), a.long(), a.long(), a.long()];
            Ok(0)
        },
    ),
    ("bool ::TVPCheckExistentLocalFile(const ttstr &)", |a| {
        Ok(Path::new(&text(a.long()).to_string()).is_file().into())
    }),
    ("bool ::TVPCheckExistentLocalFolder(const ttstr &)", |a| {
        Ok(Path::new(&text(a.long()).to_string()).is_dir().into())
    }),
    ("bool ::TVPCreateFolders(const ttstr &)", |a| {
        let name = text(a.long()).to_string();
        Ok(engine().storage.borrow_mut().create_folder(&name).is_ok().into())
    }),
    ("void ::TVPSetCurrentDirectory(const ttstr &)", |a| {
        let name = text(a.long()).to_string();
        engine().storage.borrow_mut().set_current(&name);
        Ok(0)
    }),
    ("void ::TVPSetDefaultReadEncoding(const ttstr &)", |a| {
        set_default_encoding(&text(a.long()).to_string())
            .map_err(|error| Error::message(error.to_string()))?;
        Ok(0)
    }),
    ("void ::TVPSetCommandLine(const tjs_char *,const ttstr &)", |a| {
        let (name, value) = (wide(a.long()), text(a.long()));
        engine().set_argument(name.to_string(), value.to_string());
        Ok(0)
    }),
    ("ttstr ::TVPGetTemporaryName()", |a| {
        let number = &state::<TemporaryNames>().0;
        number.set(number.get() + 1);
        let name = format!("krkr_{}_{}", std::process::id(), number.get());
        return_text(a.long(), &std::env::temp_dir().join(name).to_string_lossy())
    }),
    ("tjs_int ::TVPGetAutoLoadPluginCount()", ignore),
    // 対応するものがないので、何もしない。
    ("void ::TVPDumpScriptEngine()", ignore),
    ("void ::TVPHandleApplicationMessage()", ignore),
    ("void ::TVPClearGraphicCache()", ignore),
    ("void ::TVPCreateMessageMapFile(const ttstr &)", |a| {
        a.long();
        Ok(0)
    }),
    ("void ::TVPReleaseDirectSound()", ignore),
    ("IDirectSound * ::TVPGetDirectSound()", ignore),
    ("void ::TVPEnsureDirect3DObject()", ignore),
    ("IDirect3D9 * ::TVPGetDirect3DObjectNoAddRef()", ignore),
    ("void ::TVPRegisterAcceleratorKey(HWND,char,short,short)", |a| {
        let _ = [a.long(), a.long(), a.long(), a.long()];
        Ok(0)
    }),
    ("void ::TVPUnregisterAcceleratorKey(HWND,short)", |a| {
        let _ = [a.long(), a.long()];
        Ok(0)
    }),
    ("void ::TVPDeleteAcceleratorKeyTable(HWND)", |a| {
        a.long();
        Ok(0)
    }),
];
