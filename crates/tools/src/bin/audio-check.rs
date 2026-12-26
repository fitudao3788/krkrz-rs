//! 音声を復号できることと、途中へ移っても同じ波形になることを調べる。

use std::path::PathBuf;

use krkrz_audio::{AudioSource, Decoder};
use krkrz_tools::open_game;
use krkrz_xp3::Archive;

const FILES_PER_ARCHIVE: usize = 40;
const COMPARED_FRAMES: usize = 3000;

fn check(archive: &Archive, name: &str) -> Result<(), String> {
    let entry = archive.find(name).ok_or("見つかりません")?;
    let open = || {
        Decoder::new(Box::new(
            archive.reader(entry).map_err(|error| error.to_string())?,
        ))
    };
    let mut decoder = open()?;
    let (channels, total) = (decoder.channels(), decoder.total() as usize);
    let mut samples = Vec::new();
    let frames = decoder.read(&mut samples, usize::MAX / 16);
    if frames != total {
        return Err(format!("長さが {total} のはずが {frames} でした"));
    }
    for position in [0, total / 3, total / 2, total.saturating_sub(10)] {
        decoder.seek(position as u64);
        let mut part = Vec::new();
        let count = decoder.read(&mut part, COMPARED_FRAMES);
        let expected = &samples[position * channels..(position + COMPARED_FRAMES).min(total) * channels];
        if count * channels != expected.len() || part != expected {
            let shift = (0..4000).find(|shift| {
                samples[(position + shift) * channels..].starts_with(&part[..64.min(part.len())])
            });
            return Err(format!(
                "{position}/{total} へ移ると違う波形になりました(ずれ {shift:?}、{count} フレーム)"
            ));
        }
    }
    Ok(())
}

fn main() {
    let folder = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .expect("ゲームのフォルダーを指定してください"),
    );
    let game = open_game(&folder, &std::env::temp_dir()).expect("ゲームを開けません");
    std::thread::scope(|scope| {
        for name in ["bgm", "voice", "voice2", "data", "data2"] {
            let (folder, game) = (&folder, &game);
            scope.spawn(move || {
                let archive = Archive::open(folder.join(name).with_extension("xp3"), game.cipher.clone())
                    .expect("開けません");
                let names: Vec<_> = archive
                    .entries()
                    .iter()
                    .map(|entry| entry.name.clone())
                    .filter(|name| name.ends_with(".ogg"))
                    .collect();
                let step = (names.len() / FILES_PER_ARCHIVE).max(1);
                let checked: Vec<_> = names.iter().step_by(step).collect();
                let failures: Vec<_> = checked
                    .iter()
                    .filter_map(|name| Some((*name, check(&archive, name).err()?)))
                    .collect();
                println!("{name}: {} 個中 {} 個が失敗", checked.len(), failures.len());
                for (file, error) in failures.iter().take(4) {
                    println!("    {file}: {error}");
                }
            });
        }
    });
}
