//! 動画を開き、先頭と途中の画像と音声が読めるかを調べる。

use std::{path::PathBuf, time::Instant};

use krkrz_audio::Block;
use krkrz_tools::open_game;

const EXTENSIONS: [&str; 5] = [".wmv", ".mpg", ".mpeg", ".mp4", ".avi"];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args_os().skip(1);
    let folder = PathBuf::from(
        arguments
            .next()
            .ok_or("使い方: video-check <ゲームのフォルダー> [名前の一部]")?,
    );
    let filter = arguments
        .next()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let game = open_game(&folder, &std::env::temp_dir())?;
    for archive in game.archives() {
        for entry in archive
            .entries()
            .iter()
            .filter(|entry| entry.name.contains(&filter))
        {
            if !EXTENSIONS
                .iter()
                .any(|extension| entry.name.to_lowercase().ends_with(extension))
            {
                continue;
            }
            let start = Instant::now();
            let mut video = match krkrz_video::open(Box::new(archive.reader(entry)?)) {
                Ok(video) => video,
                Err(error) => {
                    println!("{}: {error}", entry.name);
                    continue;
                }
            };
            let info = video.info();
            println!("{}: {info:?} 開くまで {:?}", entry.name, start.elapsed());
            for position in [0, info.milliseconds / 2] {
                video.seek(position);
                let start = Instant::now();
                let frames: Vec<_> = std::iter::from_fn(|| video.read()).take(30).collect();
                let brightness = frames.last().map_or(0, |(_, image)| {
                    let sum: u64 = (0..image.height())
                        .flat_map(|y| image.row(y))
                        .map(|pixel| u64::from(pixel >> 8 & 0xff))
                        .sum();
                    sum / (image.width() as u64 * image.height() as u64).max(1)
                });
                let times: Vec<_> = frames.iter().map(|(time, _)| time).collect();
                println!(
                    "  {position} ms から {} 枚 {:?}〜{:?}: {:?}、明るさ {brightness}",
                    frames.len(),
                    times.first(),
                    times.last(),
                    start.elapsed()
                );
            }
            if let Some(mut audio) = video.take_audio() {
                audio.seek(audio.total() / 2);
                let mut block = Block::default();
                audio.read(&mut block, audio.rate() as usize);
                let loudest = block
                    .samples
                    .iter()
                    .fold(0.0f32, |loudest, sample| loudest.max(sample.abs()));
                println!(
                    "  音声 {} Hz {} ch {} フレーム、途中の 1 秒の最大 {loudest}",
                    audio.rate(),
                    audio.channels(),
                    audio.total()
                );
            }
        }
    }
    Ok(())
}
