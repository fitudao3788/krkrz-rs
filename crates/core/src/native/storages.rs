//! `Storages` クラス。ファイルの場所、名前、選択。

use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use crate::{
    dialog::choose_file,
    engine::engine,
    platform::FileRequest,
    storage::{self, Storage},
};

fn with_name(call: &Call, operation: impl FnOnce(&mut Storage, &str) -> Value) -> Result<Value> {
    call.require(1)?;
    let name = call.get::<String>(0)?;
    Ok(operation(&mut engine().storage.borrow_mut(), &name))
}

/// OS のファイル名の形にする。
pub fn local_name(name: &str) -> String {
    let path = name.strip_prefix("file://./").unwrap_or(name);
    match path.split_once('/') {
        Some((drive, rest)) if drive.len() == 1 => format!("{drive}:\\{}", rest.replace('/', "\\")),
        _ => path.replace('/', "\\"),
    }
}

/// `説明|*.拡張子;*.拡張子` の形の、ファイルの種類。
fn parse_filter(text: &str) -> (String, Vec<String>) {
    let (label, patterns) = text.split_once('|').unwrap_or((text, text));
    let extensions = patterns
        .split(';')
        .filter_map(|pattern| Some(pattern.trim().rsplit_once('.')?.1.to_string()));
    (
        label.into(),
        extensions.filter(|extension| !extension.contains('*')).collect(),
    )
}

/// 条件の辞書を渡して、利用者にファイルを選んでもらう。選んだ名前は辞書に入れる。
fn select_file(call: &Call) -> Result<Value> {
    call.require(1)?;
    let options = call.arg(0).object()?;
    let given = |name: &str| options.slot(&name.into()).filter(|value| !value.is_void());
    let text = |name: &str| {
        given(name).map_or(Ok(String::new()), |value| {
            Ok::<_, Error>(value.string()?.to_string())
        })
    };
    let mut filters = match given("filter") {
        Some(filter) => match filter.as_object().and_then(Object::items) {
            Some(items) => items
                .borrow()
                .iter()
                .map(|item| Ok(parse_filter(&item.string()?.to_string())))
                .collect::<Result<_>>()?,
            None => vec![parse_filter(&filter.string()?.to_string())],
        },
        None => Vec::new(),
    };
    // 初めに選んでおく種類を、先頭に置く。番号は 1 から始まる。
    let chosen = given("filterIndex").map_or(Ok(1), |value| value.int())?;
    if let Some(chosen) = usize::try_from(chosen - 1)
        .ok()
        .filter(|&chosen| chosen < filters.len())
    {
        filters[..=chosen].rotate_right(1);
    }
    let engine = engine();
    let folder = text("initialDir")?;
    let request = FileRequest {
        title: text("title")?,
        folder: (!folder.is_empty())
            .then(|| engine.storage.borrow().starting_folder(&folder))
            .flatten(),
        name: storage::file_name(&text("name")?).into(),
        filters,
        extension: text("defaultExt")?.trim_start_matches('.').into(),
        is_save: given("save").is_some_and(|value| value.truthy()),
    };
    let Some(mut path) = choose_file(&request) else {
        return Ok(false.into());
    };
    if path.extension().is_none() && !request.extension.is_empty() {
        path.set_extension(&request.extension);
    }
    let name = engine.storage.borrow_mut().grant(&path);
    options.put("name".into(), name.into(), 0);
    Ok(true.into())
}

pub fn register(global: &Object) {
    ClassBuilder::new("Storages", |_| {})
        .static_method("addAutoPath", |call| {
            with_name(call, |storage, name| {
                storage.add_auto_path(name);
                Value::Void
            })
        })
        .static_method("removeAutoPath", |call| {
            with_name(call, |storage, name| {
                storage.remove_auto_path(name);
                Value::Void
            })
        })
        .static_method("getFullPath", |call| {
            with_name(call, |storage, name| storage.normalize(name).into())
        })
        .static_method("getPlacedPath", |call| {
            with_name(call, |storage, name| {
                storage.find(name).unwrap_or_default().into()
            })
        })
        .static_method("isExistentStorage", |call| {
            with_name(call, |storage, name| storage.find(name).is_some().into())
        })
        .static_method("extractStorageExt", |call| {
            with_name(call, |_, name| storage::extension(name).into())
        })
        .static_method("extractStorageName", |call| {
            with_name(call, |_, name| storage::file_name(name).into())
        })
        .static_method("extractStoragePath", |call| {
            with_name(call, |_, name| storage::folder_name(name).into())
        })
        .static_method("chopStorageExt", |call| {
            with_name(call, |_, name| {
                name[..name.len() - storage::extension(name).len()].into()
            })
        })
        .static_method("clearArchiveCache", |_| {
            engine().storage.borrow_mut().refresh();
            Ok(Value::Void)
        })
        .static_method("getLocalName", |call| {
            with_name(call, |storage, name| local_name(&storage.normalize(name)).into())
        })
        .static_method("searchCD", |_| Ok("".into()))
        .static_method("selectFile", select_file)
        .register(global);
}
