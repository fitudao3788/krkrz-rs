//! 全ファイルをメモリ上で復号し、索引のチェックサムと照合する。内容は保存も表示もしない。

use std::{
    error::Error,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    time::{Duration, Instant},
};

use krkrz_tools::open_game;
use krkrz_xp3::{Archive, Entry};
use simd_adler32::Adler32;

const CHUNK_SIZE: usize = 64 * 1024;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn main() -> Result<()> {
    let folder = std::env::args_os()
        .nth(1)
        .ok_or("使い方: xp3-check <ゲームのフォルダー>")?;
    let paths = game_files(Path::new(&folder))?;

    let started = Instant::now();
    let cipher = open_game(folder.as_ref(), &std::env::temp_dir())?
        .cipher
        .ok_or("対応する復号の方式がありません")?;
    println!("鍵の準備: {:.0?}", started.elapsed());

    let started = Instant::now();
    let archives = with_extension(&paths, "xp3")
        .map(|path| Ok((path, Archive::open(path, Some(cipher.clone()))?)))
        .collect::<Result<Vec<_>>>()?;
    println!("索引の読み込み: {:.0?}", started.elapsed());

    let mut failed = 0;
    for (path, archive) in &archives {
        failed += verify(path, archive, cipher.applies_to_all())?;
    }
    compare_loading(&archives)?;
    if failed > 0 {
        return Err(format!("{failed} 件が一致しません").into());
    }
    Ok(())
}

fn game_files(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(folder)?
        .map(|item| Ok(item?.path()))
        .collect::<Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn with_extension<'a>(paths: &'a [PathBuf], extension: &'a str) -> impl Iterator<Item = &'a PathBuf> {
    paths.iter().filter(move |path| {
        path.extension()
            .is_some_and(|found| found.eq_ignore_ascii_case(extension))
    })
}

/// 一致しなかった件数を返す。
fn verify(path: &Path, archive: &Archive, all: bool) -> Result<usize> {
    let entries = archive.entries().iter();
    let entries: Vec<&Entry> = entries.filter(|entry| all || entry.protected).collect();
    let (next, failed, bytes) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicU64::new(0));
    let started = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, usize::from) {
            scope.spawn(|| {
                let mut buffer = vec![0; CHUNK_SIZE];
                while let Some(entry) = entries.get(next.fetch_add(1, Relaxed)) {
                    if !matches!(checksum(archive, entry, &mut buffer), Ok(sum) if sum == entry.hash) {
                        failed.fetch_add(1, Relaxed);
                    }
                    bytes.fetch_add(entry.size, Relaxed);
                }
            });
        }
    });
    let megabytes = bytes.into_inner() as f64 / 1e6;
    let failed = failed.into_inner();
    let compressed = entries
        .iter()
        .filter(|entry| entry.segments.iter().any(|part| part.compressed))
        .count();
    println!(
        "{:<12} {:>6} 件中 {:>6} 件一致 (圧縮 {compressed:>6} 件) {megabytes:>6.0} MB {:>6.0} MB/s",
        path.file_name().unwrap_or_default().to_string_lossy(),
        entries.len(),
        entries.len() - failed,
        megabytes / started.elapsed().as_secs_f64(),
    );
    Ok(failed)
}

fn checksum(archive: &Archive, entry: &Entry, buffer: &mut [u8]) -> Result<u32> {
    let mut reader = archive.reader(entry)?;
    let mut checksum = Adler32::new();
    loop {
        match reader.read(buffer)? {
            0 => return Ok(checksum.finish()),
            count => checksum.write(&buffer[..count]),
        }
    }
}

/// 種類ごとの最大のファイルで、使い始められるまでの時間を比べる。
fn compare_loading(archives: &[(&PathBuf, Archive)]) -> Result<()> {
    println!("\n種類    大きさ      先頭 64 KB まで   全体を読み込む (OS のキャッシュあり、中央値)");
    for extension in [".wmv", ".ogg", ".psb", ".png", ".ks"] {
        let largest = archives
            .iter()
            .flat_map(|(_, archive)| archive.entries().iter().map(move |entry| (archive, entry)))
            .filter(|(_, entry)| entry.protected && entry.name.to_lowercase().ends_with(extension))
            .max_by_key(|(_, entry)| entry.size);
        let Some((archive, entry)) = largest else { continue };
        let first = median(|| {
            let length = CHUNK_SIZE.min(entry.size as usize);
            archive.reader(entry)?.read_exact(&mut vec![0; length])?;
            Ok(())
        })?;
        let whole = median(|| {
            archive
                .reader(entry)?
                .read_exact(&mut vec![0; entry.size as usize])?;
            Ok(())
        })?;
        println!(
            "{extension:<6} {:>8.2} MB {first:>14.1?} {whole:>14.1?}",
            entry.size as f64 / 1e6
        );
    }
    Ok(())
}

fn median(mut run: impl FnMut() -> Result<()>) -> Result<Duration> {
    let mut times = Vec::new();
    for _ in 0..11 {
        let started = Instant::now();
        run()?;
        times.push(started.elapsed());
    }
    times.sort();
    Ok(times[times.len() / 2])
}
