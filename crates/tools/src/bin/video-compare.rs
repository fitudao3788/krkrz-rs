//! OS の機能を使わない動画の復号を、OS の復号と比べる。

use std::path::PathBuf;

use krkrz_audio::{Block, ReadSeek, Track};
use krkrz_core::platform::VideoDecoder;
use krkrz_graphics::Bitmap;
use krkrz_tools::open_game;
use rayon::prelude::*;

/// 音声のずれを探す範囲。フレーム。
const MAX_SHIFT: usize = 6000;
/// 比べる音声の長さ。フレーム。
const COMPARED: usize = 40_000;

/// 色の差の平均と最大。
fn difference(left: &Bitmap, right: &Bitmap) -> (f64, u8) {
    let (mut sum, mut largest, mut count) = (0u64, 0, 0u64);
    for y in 0..left.height().min(right.height()) {
        for (left, right) in left.row(y).iter().zip(right.row(y)) {
            for (left, right) in left.to_le_bytes().into_iter().zip(right.to_le_bytes()).take(3) {
                let difference = left.abs_diff(right);
                sum += u64::from(difference);
                largest = largest.max(difference);
                count += 1;
            }
        }
    }
    (sum as f64 / count.max(1) as f64, largest)
}

/// 映像を比べ、結果を表示する。
fn compare_pictures(system: &mut dyn VideoDecoder, own: &mut dyn VideoDecoder, count: usize) {
    let (mut worst, mut sum, mut frames) = ((0.0, 0, 0), 0.0, 0);
    let mut theirs = system.read();
    let mut largest_gap = 0;
    while frames < count
        && let Some((time, image)) = own.read()
    {
        while theirs.as_ref().is_some_and(|(other, _)| other + 5 < time) {
            theirs = system.read();
        }
        let Some((other, reference)) = &theirs else { break };
        largest_gap = largest_gap.max(other.abs_diff(time));
        let (average, largest) = difference(&image, reference);
        if average > worst.0 {
            worst = (average, largest, time);
        }
        sum += average;
        frames += 1;
    }
    let average = sum / frames.max(1) as f64;
    println!("  {frames} コマ: 差の平均 {average:.3}、時刻の差の最大 {largest_gap} ms");
    println!(
        "  最も違うコマ: {} ms、平均 {:.3}、最大 {}",
        worst.2, worst.0, worst.1
    );
}

/// `start` ミリ秒からの、片側のチャンネルの音声。
fn read_audio(track: &mut Track, start: u64) -> Vec<f32> {
    if start > 0 {
        track.seek(start * u64::from(track.rate()) / 1000);
    }
    let (mut block, mut samples) = (Block::default(), Vec::new());
    while samples.len() < COMPARED + MAX_SHIFT && track.read(&mut block, 4096) {
        samples.extend(block.samples.iter().step_by(track.channels()));
    }
    samples
}

/// 音声を比べ、結果を表示する。
fn compare_audio(system: &mut Track, own: &mut Track, start: u64) {
    println!(
        "  音声 {} Hz {} ch、長さ OS {} 自前 {}",
        own.rate(),
        own.channels(),
        system.total(),
        own.total()
    );
    let (theirs, ours) = (read_audio(system, start), read_audio(own, start));
    let error = |shift: i64| {
        let (skip_theirs, skip_ours) = (shift.max(0) as usize, (-shift).max(0) as usize);
        let pairs = theirs
            .iter()
            .skip(skip_theirs)
            .zip(ours.iter().skip(skip_ours))
            .take(COMPARED);
        pairs
            .map(|(left, right): (&f32, &f32)| (left - right).powi(2))
            .sum::<f32>()
    };
    let limit = MAX_SHIFT as i64;
    let shift = (-limit..=limit)
        .into_par_iter()
        .min_by(|left, right| error(*left).total_cmp(&error(*right)))
        .unwrap_or(0);
    let power: f32 = theirs.iter().take(COMPARED).map(|sample| sample.powi(2)).sum();
    println!(
        "  音声のずれ {shift} フレーム、誤差の割合 {:.6}",
        error(shift) / power.max(1e-9)
    );
}

fn compare(
    name: &str,
    [system, own]: [Box<dyn ReadSeek>; 2],
    start: u64,
    count: usize,
) -> Result<(), String> {
    let (mut system, mut own) = (krkrz_video::open(system)?, krkrz_video::open_portable(own)?);
    println!("{name}\n  OS   {:?}\n  自前 {:?}", system.info(), own.info());
    if start > 0 {
        system.seek(start);
        own.seek(start);
    }
    compare_pictures(&mut *system, &mut *own, count);
    match (system.take_audio(), own.take_audio()) {
        (Some(mut system), Some(mut own)) => compare_audio(&mut system, &mut own, start),
        (system, own) => println!("  音声の有無 OS {} 自前 {}", system.is_some(), own.is_some()),
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let usage = "使い方: video-compare <ゲームのフォルダーか動画> <名前の一部> [開始ミリ秒] [コマ数]";
    let folder = PathBuf::from(arguments.next().ok_or(usage)?);
    let filter = arguments.next().ok_or(usage)?;
    let start: u64 = arguments.next().map_or(Ok(0), |text| text.parse())?;
    let count: usize = arguments.next().map_or(Ok(300), |text| text.parse())?;
    if folder.is_file() {
        let open = || std::fs::File::open(&folder).map(|file| Box::new(file) as Box<dyn ReadSeek>);
        return Ok(compare(&filter, [open()?, open()?], start, count)?);
    }
    let game = open_game(&folder, &std::env::temp_dir())?;
    for archive in game.archives() {
        for entry in archive
            .entries()
            .iter()
            .filter(|entry| entry.name.ends_with(".wmv") && entry.name.contains(&filter))
        {
            let open = || {
                archive
                    .reader(entry)
                    .map(|reader| Box::new(reader) as Box<dyn ReadSeek>)
            };
            compare(&entry.name, [open()?, open()?], start, count)?;
        }
    }
    Ok(())
}
