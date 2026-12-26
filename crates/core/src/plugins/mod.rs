//! 原作では DLL として提供される機能。

mod alpha_movie;
mod csv_parser;
mod data_pack;
mod dialog;
mod draw_device;
mod files;
mod kag_parser;
mod layer_effects;
mod layer_ex_draw;
mod menu;
mod ole;
mod process;
mod psb_file;
mod psd_file;
mod scripts_ex;
mod structure_text;
mod system_ex;
mod text_render;
mod transitions;
mod window_ex;

use krkrz_tjs2::{ClassBuilder, Object, Result, Value, global};

use crate::{engine::engine, native};

/// 裏で動いているものの様子を調べ、イベントを送る。
pub fn advance() {
    process::poll();
}

/// `name` は拡張子を除いた小文字の名前。
pub fn link(name: &str) -> Result<()> {
    let global = global();
    let engine = engine();
    let load_library = || engine.library_loader.map_or(Ok(false), |load| load(name));
    // `-dll=名前,名前` では、Rust で作ったものよりゲームの DLL を優先する。
    let preferred = engine.argument("-dll").unwrap_or_default();
    if preferred.split(',').any(|preferred| preferred == name) && load_library()? {
        return Ok(());
    }
    match name {
        "kagparser" | "kagparserex" => kag_parser::register(&global),
        "layereximage" => layer_effects::register_image(&global),
        "layerexraster" => layer_effects::register_raster(&global),
        "layerexbtoa" => layer_effects::register_alpha(&global),
        "layerexsave" => layer_effects::register_save(&global),
        "shrinkcopy" => layer_effects::register_shrink(&global),
        "scriptsex" => scripts_ex::register(&global),
        "datapack" => data_pack::register(&global),
        "alphamovie" => alpha_movie::register(&global),
        "csvparser" => csv_parser::register(&global),
        "fstat" => files::register(&global),
        "savestruct" => structure_text::register_structure(&global),
        "json" => structure_text::register_json(&global),
        "systemex" => system_ex::register(&global),
        "process" => process::register(&global),
        "textrender" => text_render::register(&global),
        "psbfile" => psb_file::register(&global),
        "psd" | "psdfile" => psd_file::register(&global),
        "getsample" => native::sound::register_samples(&global),
        "menu" => menu::register(&global)?,
        "win32dialog" => dialog::register(&global)?,
        "win32ole" => ole::register(&global)?,
        "windowex" => window_ex::register(&global)?,
        "layerexdraw" => layer_ex_draw::register(&global)?,
        "addfont" => layer_ex_draw::register_fonts(&global),
        // LZ4 で縮めたファイルは、`Storage` が `lzfs://./` を見て展開する。
        "lzfs" => {}
        // Ogg は、音声の再生そのものが対応している。
        "wuvorbis" | "wuopus" => {}
        "extrans" => transitions::register_extended(),
        "extnagano" => transitions::register_nagano(),
        "packinone" => link_pack(&global)?,
        // Direct3D の描画装置は持たないので、スクリプトには通常のレイヤーを使う構成を選ばせる。
        "drawdeviced3d" | "drawdeviced3dz" => draw_device::register(&global)?,
        _ if let Some(plugin) = engine.extensions.iter().find(|plugin| plugin.name == name) => {
            (plugin.register)(&global)?
        }
        _ if !load_library()? => engine.log(&format!("未対応のプラグイン: {name}")),
        _ => {}
    }
    Ok(())
}

/// スクリプトだけで実現できる機能を読み込む。`クラス名__members` というクラスの中身は、そのクラスに足す。
pub fn run_script(source: &str, name: &str) -> Result<()> {
    let source: Vec<u16> = source.encode_utf16().collect();
    krkrz_tjs2::execute(&source, name, None)?;
    let global = global();
    for (name, value) in global.members() {
        let name = name.to_string();
        let Some(target) = name.strip_suffix("__members") else {
            continue;
        };
        global.delete_member(&name.as_str().into())?;
        let (Ok(added), Some(target)) = (value.object(), global.slot(&target.into())) else {
            continue;
        };
        for (member, value) in added.members() {
            if let Value::Object(Some(body), _) = value
                && member.to_string() != name
            {
                target.object()?.put(member, Value::bound(body, None), 0);
            }
        }
    }
    Ok(())
}

/// `PackinOne.dll` は、複数のプラグインを 1 つにまとめたもの。
fn link_pack(global: &Object) -> Result<()> {
    let parts = [
        "layereximage",
        "layerexraster",
        "layerexbtoa",
        "shrinkcopy",
        "scriptsex",
        "csvparser",
        "fstat",
        "savestruct",
        "systemex",
        "process",
        "addfont",
        "datapack",
    ];
    for part in parts {
        link(part)?;
    }
    ClassBuilder::extend(global, "Storages").static_method("addAutoPathRecursive", |call| {
        call.require(1)?;
        engine()
            .storage
            .borrow_mut()
            .add_auto_path_recursive(&call.get::<String>(0)?);
        Ok(Value::Void)
    });
    Ok(())
}
