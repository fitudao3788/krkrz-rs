//! 画素の関数が使う、エミュレーターのメモリーの行の読み書き。

use krkrz_tjs2::Result;

use crate::runtime::{Arguments, with};

pub fn read(address: u32, size: usize) -> Vec<u8> {
    with(|runtime| {
        let bytes = runtime.memory().slice(address, size as u32);
        bytes.map_or_else(|| vec![0; size], <[u8]>::to_vec)
    })
}

pub fn longs(address: u32, count: usize) -> Vec<u32> {
    let bytes = read(address, count * 4);
    let longs = bytes.as_chunks().0.iter().map(|long| u32::from_le_bytes(*long));
    longs.collect()
}

pub fn words(address: u32, count: usize) -> Vec<u16> {
    let bytes = read(address, count * 2);
    let words = bytes.as_chunks().0.iter().map(|word| u16::from_le_bytes(*word));
    words.collect()
}

pub fn write(address: u32, bytes: &[u8]) -> Result<u64> {
    with(|runtime| runtime.memory().write_all(address, bytes));
    Ok(0)
}

pub fn write_longs(address: u32, longs: impl IntoIterator<Item = u32>) -> Result<u64> {
    let bytes: Vec<u8> = longs.into_iter().flat_map(u32::to_le_bytes).collect();
    write(address, &bytes)
}

pub fn write_words(address: u32, words: impl IntoIterator<Item = u16>) -> Result<u64> {
    let bytes: Vec<u8> = words.into_iter().flat_map(u16::to_le_bytes).collect();
    write(address, &bytes)
}

/// 画素の数の引数。
pub fn count(arguments: &mut Arguments) -> usize {
    arguments.int().max(0) as usize
}
