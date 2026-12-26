//! E-mote のモデルを読み込み、描画に使われる機能と所要時間を調べる。
//!
//! 名前を `頭:体:動き` のように並べると、結合したモデルを調べる。3 つ目の引数があれば、部品の一覧も出す。

use std::{collections::BTreeMap, io::Read, path::PathBuf, time::Instant};

use eluna::{EmoteLoadOptions, EmoteRuntime, PsbValue};
use krkrz_core::storage::decompress;
use krkrz_cxdec::emote_key_candidates;
use krkrz_tools::{Game, open_game};

type AnyError = Box<dyn std::error::Error>;

/// 名前が条件に合うモデルを順に開いて渡す。
fn for_each_model(
    game: &Game,
    keys: &[u32],
    matches: impl Fn(&str) -> bool,
    mut visit: impl FnMut(&str, usize, EmoteRuntime) -> Result<(), AnyError>,
) -> Result<(), AnyError> {
    for archive in game.archives() {
        for entry in archive
            .entries()
            .iter()
            .filter(|entry| entry.name.ends_with(".psb") && matches(&entry.name))
        {
            let mut bytes = Vec::new();
            archive.reader(entry)?.read_to_end(&mut bytes)?;
            let bytes = decompress(bytes)?;
            let keyed = keys
                .iter()
                .map(|key| EmoteLoadOptions::default().with_emote_key(*key));
            let mut attempts = std::iter::once(EmoteLoadOptions::default()).chain(keyed);
            match attempts.find_map(|options| EmoteRuntime::from_bytes(&bytes, options).ok()) {
                Some(runtime) => visit(&entry.name, bytes.len(), runtime)?,
                None => println!("{}: 開けません", entry.name),
            }
        }
    }
    Ok(())
}

fn describe(name: &str, mut runtime: EmoteRuntime, details: bool) -> Result<(), AnyError> {
    let start = Instant::now();
    for _ in 0..10 {
        runtime.progress_ticks(1.0)?;
    }
    println!("{name}: 更新 {:?}", start.elapsed() / 10);
    println!("  動作 {:?}", runtime.active_motion());
    for (name, object) in runtime
        .root()
        .field("object")
        .and_then(PsbValue::as_object)
        .unwrap_or_default()
    {
        let motions = object
            .field("motion")
            .and_then(PsbValue::as_object)
            .unwrap_or_default();
        println!(
            "  物 {name}: {}",
            motions
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    println!("  主 {:?}", runtime.main_timeline_labels());
    println!("  差分 {:?}", runtime.diff_timeline_labels());
    println!("  変数 {:?}", runtime.variable_names());
    println!("  範囲 {:?}", runtime.bounds());
    for (name, texture) in runtime.texture_sources() {
        println!(
            "  画像 {name} {}x{} {:?} {:?} {} 個",
            texture.width,
            texture.height,
            texture.format,
            texture.compress,
            texture.icons.len()
        );
    }
    let mut features = BTreeMap::new();
    for sprite in runtime.sprites() {
        let info = &sprite.draw_frame_info;
        let key = format!(
            "混色 {:#x} 型 {} 印 {} 段 {} 種 {:?} 網 {} 切 {} 見 {} 提 {}",
            sprite.blend_mode,
            info.stencil_type,
            info.stencil_composite_item,
            info.stencil_phase,
            info.pass,
            sprite.mesh.is_some(),
            info.clip_rect.is_some(),
            sprite.visible,
            info.submitted_to_draw_frame,
        );
        *features.entry(key).or_insert(0) += 1;
    }
    features
        .iter()
        .for_each(|(key, count)| println!("  {count} × {key}"));
    if details {
        for state in runtime
            .scene()
            .layer_states
            .iter()
            .filter(|state| state.draw_frame_info.stencil_type != 0)
        {
            let info = &state.draw_frame_info;
            println!(
                "マスク {} 鍵 {:?} 層の型 {} 印 {} 段 {} 有効 {} 見 {} 名前 {:?} 元 {:?} 親 {:?} 拭き {}",
                info.path,
                info.native_draw_key,
                info.layer_type,
                info.stencil_type,
                info.stencil_phase,
                info.ready_to_draw,
                state.visible,
                info.stencil_composite_mask_layer_list,
                runtime
                    .scene()
                    .composite_mask_sources_by_key
                    .get(&info.native_draw_key),
                info.stencil_parent_native_key,
                info.stencil_wipe_enabled,
            );
        }
        for sprite in runtime.sprites() {
            println!(
                "絵 z {} {} 鍵 {:?} マスクの親 {:?} 段 {} 中心 ({}, {}) 大きさ {}x{} 変形 {:?} 不透明度 {} 見 {}",
                sprite.z,
                sprite.draw_frame_info.path,
                sprite.draw_frame_info.native_draw_key,
                sprite.draw_frame_info.stencil_parent_native_key,
                sprite.draw_frame_info.stencil_phase,
                sprite.center_x,
                sprite.center_y,
                sprite.width,
                sprite.height,
                sprite.world_transform,
                sprite.opacity,
                sprite.visible,
            );
        }
    }
    Ok(())
}

fn main() -> Result<(), AnyError> {
    let mut arguments = std::env::args_os().skip(1);
    let folder = PathBuf::from(
        arguments
            .next()
            .ok_or("使い方: emote-check <ゲームのフォルダー> <名前の一部> [詳細]")?,
    );
    let filter = arguments
        .next()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let details = arguments.next().is_some();
    let game = open_game(&folder, &std::env::temp_dir())?;
    let keys = emote_key_candidates(&std::fs::read(folder.join("plugin/emoteplayer.dll"))?);
    println!("鍵の候補: {} 個", keys.len());
    if !filter.contains(':') {
        return for_each_model(
            &game,
            &keys,
            |name| name.contains(&filter),
            |name, size, runtime| {
                println!("{} KB", size / 1024);
                describe(name, runtime, details)
            },
        );
    }
    let mut parts = Vec::new();
    for part in filter.split(':') {
        let file = format!("{part}.psb");
        for_each_model(
            &game,
            &keys,
            |name| name.rsplit('/').next() == Some(&file),
            |_, _, runtime| {
                parts.push(runtime);
                Ok(())
            },
        )?;
    }
    let last = parts.last().ok_or("モデルがありません")?;
    let mut joined = EmoteRuntime::join(&parts.iter().collect::<Vec<_>>())?;
    let base = last
        .root()
        .field("metadata")
        .and_then(|metadata| metadata.field("base"));
    if let Some(motion) = base.and_then(|base| base.field_str("motion")) {
        joined.start_motion(motion)?;
    }
    describe(&filter, joined.with_metadata_of(last)?, details)
}
