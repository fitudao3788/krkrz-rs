//! 文字列を含むファイルを探し、その前後を表示する。文字コードは UTF-8、UTF-16、Shift_JIS のどれでもよい。

use std::{error::Error, io::Read, path::PathBuf};

use krkrz_core::storage::decompress;
use krkrz_tools::open_game;

/// 大きな画像や音声は調べない。
const MAX_SIZE: u64 = 8 << 20;
const AROUND: usize = 60;

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args().skip(1);
    let usage = "使い方: find-text <ゲームのフォルダー> <文字列>";
    let folder = PathBuf::from(arguments.next().ok_or(usage)?);
    let text = arguments.next().ok_or(usage)?;
    let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let game = open_game(&folder, &std::env::temp_dir())?;
    for archive in game.archives() {
        for entry in archive.entries().iter().filter(|entry| entry.size < MAX_SIZE) {
            if [".ogg", ".tlg", ".png", ".jpg", ".pbd", ".sli"]
                .iter()
                .any(|extension| entry.name.ends_with(extension))
            {
                continue;
            }
            let mut bytes = Vec::new();
            archive.reader(entry)?.read_to_end(&mut bytes)?;
            let bytes = decompress(bytes).unwrap_or_default();
            for (word, is_wide) in [(text.as_bytes(), false), (&wide[..], true)] {
                let Some(position) = bytes.windows(word.len()).position(|part| part == word) else {
                    continue;
                };
                let start = position.saturating_sub(AROUND) & !1 | position & 1;
                let around = &bytes[start..bytes.len().min(position + word.len() + AROUND)];
                let shown = if is_wide {
                    String::from_utf16_lossy(
                        &around
                            .as_chunks()
                            .0
                            .iter()
                            .map(|pair| u16::from_le_bytes(*pair))
                            .collect::<Vec<_>>(),
                    )
                } else {
                    String::from_utf8_lossy(around).into_owned()
                };
                println!("{}: {}", entry.name, shown.escape_debug());
            }
        }
    }
    Ok(())
}
