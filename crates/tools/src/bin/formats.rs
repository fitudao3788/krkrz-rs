//! 各アーカイブに含まれるファイルを、拡張子と先頭の数バイトで分類する。

use std::{collections::BTreeMap, io::Read, path::PathBuf};

use krkrz_tools::open_game;
use krkrz_xp3::Archive;

fn main() {
    let folder = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .expect("ゲームのフォルダーを指定してください"),
    );
    let game = open_game(&folder, &std::env::temp_dir()).expect("ゲームを開けません");
    for path in std::fs::read_dir(&folder)
        .expect("フォルダーを読めません")
        .flatten()
        .map(|item| item.path())
    {
        if path.extension().is_none_or(|extension| extension != "xp3") {
            continue;
        }
        let Ok(archive) = Archive::open(&path, game.cipher.clone()) else {
            continue;
        };
        let mut kinds: BTreeMap<(String, String), (usize, String)> = BTreeMap::new();
        for entry in archive.entries() {
            let extension = entry
                .name
                .rsplit_once('.')
                .map_or("", |(_, extension)| extension)
                .to_lowercase();
            let mut head = [0; 44];
            let length = archive
                .reader(entry)
                .and_then(|mut file| file.read(&mut head))
                .unwrap_or(0);
            // Ogg は、最初のページの中身で種類が分かる。
            let shown = if head.starts_with(b"OggS") {
                &head[28..36]
            } else {
                &head[..length.min(8)]
            };
            let mark = shown.escape_ascii().to_string();
            let mark = if extension == "txt" || extension == "tjs" {
                String::new()
            } else {
                mark
            };
            let kind = kinds
                .entry((extension, mark))
                .or_insert_with(|| (0, entry.name.clone()));
            kind.0 += 1;
        }
        println!("== {}", path.file_name().unwrap_or_default().to_string_lossy());
        for ((extension, mark), (count, example)) in kinds.into_iter().filter(|(_, (count, _))| *count > 0) {
            println!("{count:7} .{extension} {mark}  {example}");
        }
    }
}
