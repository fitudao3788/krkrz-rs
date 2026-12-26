//! 本編のデータで、指定した項目にどんな値が何回使われているかを数える。
//!
//! `項目=値` と書くと、その値を持つ辞書の中身を 1 つずつ数える。`=値` なら、場所を問わずその文字列を数える。

use std::{collections::BTreeMap, error::Error, io::Read, path::PathBuf};

use krkrz_core::storage::decompress;
use krkrz_psb::{Document, Value};
use krkrz_tools::open_game;

fn show(value: &Value) -> String {
    match value {
        Value::Object(object) => {
            let members: Vec<_> = object
                .iter()
                .map(|(name, value)| format!("{name}:{}", show(&value)))
                .collect();
            format!("{{{}}}", members.join(" "))
        }
        Value::List(list) => format!(
            "[{}]",
            list.iter()
                .map(|value| show(&value))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        Value::Null => "null".into(),
        Value::Bool(value) => value.to_string(),
        Value::Integer(value) => value.to_string(),
        Value::Real(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Numbers(values) => format!("{values:?}"),
        Value::Chunk(chunk) => format!("<{} バイト>", chunk.bytes().len()),
    }
}

fn count(value: &Value, keys: &[(String, Option<String>)], found: &mut BTreeMap<String, usize>) {
    match value {
        Value::Object(object) => {
            for (key, wanted) in keys {
                let Some(value) = object.get(key) else { continue };
                let shown = show(&value);
                match wanted {
                    None => *found.entry(format!("{key} = {shown}")).or_default() += 1,
                    Some(wanted) if value.as_str() == Some(wanted) => {
                        *found.entry(show(&Value::Object(object.clone()))).or_default() += 1
                    }
                    Some(_) => {}
                }
            }
            object.iter().for_each(|(_, value)| count(&value, keys, found));
        }
        Value::List(list) => list.iter().for_each(|value| count(&value, keys, found)),
        Value::String(text)
            if keys
                .iter()
                .any(|(key, wanted)| key.is_empty() && wanted.as_ref() == Some(text)) =>
        {
            *found.entry(text.clone()).or_default() += 1;
        }
        _ => {}
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args().skip(1);
    let folder = PathBuf::from(
        arguments
            .next()
            .ok_or("使い方: scene-values <ゲームのフォルダー> <項目または 項目=値>...")?,
    );
    let keys: Vec<_> = arguments
        .map(|key| match key.split_once('=') {
            Some((key, value)) => (key.to_owned(), Some(value.to_owned())),
            None => (key, None),
        })
        .collect();
    let game = open_game(&folder, &std::env::temp_dir())?;
    let mut found = BTreeMap::new();
    for archive in game.archives() {
        for entry in archive
            .entries()
            .iter()
            .filter(|entry| entry.name.to_lowercase().ends_with(".scn"))
        {
            let mut bytes = Vec::new();
            archive.reader(entry)?.read_to_end(&mut bytes)?;
            count(&Document::new(decompress(bytes)?)?.root(), &keys, &mut found);
        }
    }
    let mut found: Vec<_> = found.into_iter().collect();
    found.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    found
        .iter()
        .for_each(|(value, count)| println!("{count:7} {value}"));
    Ok(())
}
