//! 指定した名前が、ゲームのどのスクリプトで使われているかを調べる。名前とファイル名だけを表示する。

use std::{collections::HashMap, error::Error, io::Read, path::PathBuf};

use krkrz_core::text;
use krkrz_tools::open_game;
use krkrz_xp3::Archive;

/// コンパイル済みのスクリプトでは、長さに続けて文字列が置かれている。
fn compiled_pattern(name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut bytes = (units.len() as u32).to_le_bytes().to_vec();
    bytes.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
    bytes
}

fn words(source: &str) -> impl Iterator<Item = &str> {
    source.split(|character: char| !character.is_alphanumeric() && character != '_')
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args().skip(1);
    let folder = PathBuf::from(
        arguments
            .next()
            .ok_or("使い方: name-uses <ゲームのフォルダー> <名前>...")?,
    );
    let names: Vec<String> = arguments
        .flat_map(|names| names.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .collect();
    let patterns: Vec<_> = names.iter().map(|name| compiled_pattern(name)).collect();
    let game = open_game(&folder, &std::env::temp_dir())?;
    let mut uses: HashMap<&str, Vec<String>> = HashMap::new();
    for archive in ["data", "patch", "others"] {
        let archive = Archive::open(folder.join(archive).with_extension("xp3"), game.cipher.clone())?;
        for entry in archive
            .entries()
            .iter()
            .filter(|entry| entry.name.to_lowercase().ends_with(".tjs"))
        {
            let mut bytes = Vec::new();
            archive.reader(entry)?.read_to_end(&mut bytes)?;
            let is_used: Vec<bool> = if bytes.starts_with(b"TJS2100\0") {
                patterns
                    .iter()
                    .map(|pattern| bytes.windows(pattern.len()).any(|window| window == pattern))
                    .collect()
            } else {
                let source = String::from_utf16_lossy(&text::decode(&bytes)?);
                names
                    .iter()
                    .map(|name| words(&source).any(|word| word == name))
                    .collect()
            };
            let file = entry.name.rsplit('/').next().unwrap_or_default();
            for (name, _) in names.iter().zip(is_used).filter(|(_, is_used)| *is_used) {
                uses.entry(name).or_default().push(file.to_owned());
            }
        }
    }
    for name in &names {
        let files = uses.get(name.as_str()).cloned().unwrap_or_default();
        println!(
            "{:3} {name}: {}",
            files.len(),
            files.iter().take(6).cloned().collect::<Vec<_>>().join(" ")
        );
    }
    Ok(())
}
