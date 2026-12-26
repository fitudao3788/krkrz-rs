//! Rust で作った代わりのないプラグイン (32 ビットの DLL) を、中間コードに直して動かす。
//!
//! 最初に読み込んだときに、DLL の中のすべての命令を中間コードに直し、セーブデータの場所に残す。
//! よく実行する部分は、動かしながら機械語にする。
//! DLL が使う Windows と吉里吉里の関数は、よく使われるものだけを備える。

// Android 向けの clippy は、`const` で書いた `thread_local!` を見分けられない。
#![cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]

mod code;
mod filter;
mod kirikiri;
mod machine;
mod runtime;
mod windows;

pub use filter::PluginCipher;
pub use machine::jit::set_enabled as set_jit;

use krkrz_core::{engine::engine, storage::GAME_ROOT};
use krkrz_tjs2::Result;

/// 中間コードを残すフォルダー。
const CACHE_FOLDER: &str = "savedata/dll/";

/// `name` は、拡張子を除いた小文字の名前。DLL がないか、使えなければ偽を返す。
pub fn link(name: &str) -> Result<bool> {
    let engine = engine();
    let file = {
        let mut storage = engine.storage.borrow_mut();
        let places = [
            format!("{name}.dll"),
            format!("{GAME_ROOT}{name}.dll"),
            format!("{GAME_ROOT}plugin/{name}.dll"),
        ];
        let found = places.iter().find_map(|place| storage.find(place));
        found.map(|place| storage.read(&place)).transpose()?
    };
    let Some(file) = file else {
        return Ok(false);
    };
    let cache = engine
        .storage
        .borrow_mut()
        .writable_path(&format!("{GAME_ROOT}{CACHE_FOLDER}"))
        .ok();
    let started = std::time::Instant::now();
    let loaded = runtime::load(name, &file, cache).and_then(|()| kirikiri::link(name));
    if let Err(error) = loaded {
        engine.log(&format!("{name}.dll は使えません: {error}"));
        return Ok(false);
    }
    engine.log(&format!(
        "{name}.dll を中間コードに直して読み込みました ({} ミリ秒)",
        started.elapsed().as_millis()
    ));
    Ok(true)
}
