//! `fstat.dll`。ファイル操作を `Storages` に足す。書き込みは、書き込み用のフォルダーの中だけで行う。

use std::{fs, path::Path, time::SystemTime};

use krkrz_tjs2::{Call, ClassBuilder, Object, Result, Value, from_timestamp_ms};

use super::scripts_ex::md5_text;
use crate::engine::engine;

/// 1601 年から 1970 年までの、100 ナノ秒単位の時間。
const FILETIME_OFFSET: i64 = 116_444_736_000_000_000;

fn milliseconds(time: SystemTime) -> i64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as i64)
}

fn folder(call: &Call) -> Result<String> {
    call.require(1)?;
    let name = call.get::<String>(0)?;
    Ok(if name.ends_with(['/', '\\']) {
        name
    } else {
        name + "/"
    })
}

fn listing(names: Vec<String>) -> Value {
    Object::array(names.into_iter().map(Value::from).collect()).into()
}

fn list(call: &Call) -> Result<Value> {
    let items = engine().storage.borrow_mut().list_local(&folder(call)?);
    let shown = |(name, is_folder): (String, bool)| if is_folder { name + "/" } else { name };
    Ok(listing(items.into_iter().map(shown).collect()))
}

fn tree(call: &Call) -> Result<Value> {
    let root = folder(call)?;
    let only_folders = call.get_or(1, false)?;
    let mut names = Vec::new();
    let mut pending = vec![String::new()];
    while let Some(parent) = pending.pop() {
        for (name, is_folder) in engine()
            .storage
            .borrow_mut()
            .list_local(&format!("{root}{parent}"))
        {
            let name = format!("{parent}{name}");
            if is_folder {
                names.push(format!("{name}/"));
                pending.push(format!("{name}/"));
            } else if !only_folders {
                names.push(name);
            }
        }
    }
    Ok(listing(names))
}

fn times(call: &Call, with_size: bool) -> Result<Value> {
    let name = call.get::<String>(0)?;
    let engine = engine();
    let mut storage = engine.storage.borrow_mut();
    let result = Object::dictionary();
    if with_size {
        let size = std::io::Seek::seek(&mut storage.open(&name)?, std::io::SeekFrom::End(0))?;
        result.define("size", size.into());
    }
    let modified = from_timestamp_ms(milliseconds(storage.modified(&name)?))?;
    for name in ["mtime", "atime", "ctime"] {
        result.define(name, modified.clone());
    }
    Ok(result.into())
}

/// ファイルの内容を写す。アーカイブの中にあるゲームのファイルは写さない。
fn copy(call: &Call) -> Result<Value> {
    call.require(2)?;
    let (from, to) = (call.get::<String>(0)?, call.get::<String>(1)?);
    let engine = engine();
    let mut storage = engine.storage.borrow_mut();
    let Some(source) = storage.find(&from).filter(|name| !name.contains('>')) else {
        return Ok(false.into());
    };
    if call.get_or(2, false)? && storage.find(&to).is_some() {
        return Ok(false.into());
    }
    let mut source = storage.open(&source)?;
    let mut target = fs::File::create(storage.writable_path(&to)?)?;
    Ok(std::io::copy(&mut source, &mut target).is_ok().into())
}

fn change(call: &Call, operation: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<Value> {
    call.require(1)?;
    let path = engine()
        .storage
        .borrow_mut()
        .writable_path(&call.get::<String>(0)?);
    Ok(path.and_then(|path| operation(&path)).is_ok().into())
}

fn create_folder(call: &Call) -> Result<Value> {
    Ok(engine()
        .storage
        .borrow_mut()
        .create_folder(&call.get::<String>(0)?)
        .is_ok()
        .into())
}

pub fn register(global: &Object) {
    ClassBuilder::extend(global, "Storages")
        .static_method("fstat", |call| times(call, true))
        .static_method("getTime", |call| times(call, false))
        .static_method("setTime", |_| Ok(true.into()))
        .static_method("getLastModifiedFileTime", |call| {
            let modified = engine().storage.borrow_mut().modified(&call.get::<String>(0)?);
            Ok(modified
                .map_or(0, |time| milliseconds(time) * 10_000 + FILETIME_OFFSET)
                .into())
        })
        .static_method("setLastModifiedFileTime", |_| Ok(true.into()))
        .static_method("deleteFile", |call| change(call, |path| fs::remove_file(path)))
        .static_method("truncateFile", |call| {
            let size: i64 = call.get(1)?;
            change(call, |path| {
                fs::OpenOptions::new()
                    .write(true)
                    .open(path)?
                    .set_len(size.max(0) as u64)
            })
        })
        .static_method("moveFile", |call| {
            let target = engine()
                .storage
                .borrow_mut()
                .writable_path(&call.get::<String>(1)?)?;
            if target.exists() {
                return Ok(false.into());
            }
            change(call, |path| fs::rename(path, target))
        })
        .static_method("copyFile", copy)
        .static_method("copyFileNoNormalize", copy)
        .static_method("dirlist", list)
        .static_method("dirtree", tree)
        .static_method("removeDirectory", |call| {
            change(call, |path| fs::remove_dir(path))
        })
        .static_method("createDirectory", create_folder)
        .static_method("createDirectoryNoNormalize", create_folder)
        .static_method("changeDirectory", |_| Ok(false.into()))
        .static_method("selectDirectory", |_| Ok(false.into()))
        .static_method("isExistentDirectory", |call| {
            Ok(engine()
                .storage
                .borrow_mut()
                .is_folder(&call.get::<String>(0)?)
                .into())
        })
        .static_method("isExistentStorageNoSearchNoNormalize", |call| {
            Ok(engine()
                .storage
                .borrow_mut()
                .find(&call.get::<String>(0)?)
                .is_some()
                .into())
        })
        .static_method("getDisplayName", |call| {
            Ok(crate::storage::file_name(&call.get::<String>(0)?).into())
        })
        .static_method("getMD5HashString", |call| {
            Ok(md5_text(&engine().storage.borrow_mut().read(&call.get::<String>(0)?)?).into())
        });
    ClassBuilder::new("TemporaryFiles", |_| {})
        .constructor(|_| Ok(Value::Void))
        .method("entry", |_| Ok(true.into()))
        .method("entryFolder", |_| Ok(true.into()))
        .register(global);
}
