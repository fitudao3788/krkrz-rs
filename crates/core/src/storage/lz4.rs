//! LZ4 のフレーム形式の展開。
//!
//! ブロックが互いに独立で、展開後の大きさが分かるものは、並列に展開する。

use std::io::{self, Read};

use rayon::prelude::*;

const MAGIC: [u8; 4] = [0x04, 0x22, 0x4d, 0x18];

/// ヘッダーの印。
const INDEPENDENT_BLOCKS: u8 = 0x20;
const BLOCK_CHECKSUMS: u8 = 0x10;
const CONTENT_SIZE: u8 = 0x08;
const DICTIONARY: u8 = 0x01;
/// ブロックの大きさに付く、縮めていない印。
const STORED: u32 = 0x8000_0000;
/// LZ4 で縮まる割合の上限。これより大きいという指定は信用しない。
const HIGHEST_RATIO: usize = 255;

struct Block<'a> {
    data: &'a [u8],
    is_stored: bool,
}

/// LZ4 で縮められていれば展開する。
pub fn decompress(bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    if !bytes.starts_with(&MAGIC) {
        return Ok(bytes);
    }
    match decompress_in_parallel(&bytes) {
        Some(result) => Ok(result),
        None => decompress_in_order(&bytes),
    }
}

fn decompress_in_order(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut result = Vec::new();
    lz4_flex::frame::FrameDecoder::new(bytes).read_to_end(&mut result)?;
    Ok(result)
}

/// 並列に展開できない形なら `None`。全体の検査値は確かめない。
fn decompress_in_parallel(bytes: &[u8]) -> Option<Vec<u8>> {
    let (&[flags, sizes], rest) = bytes.get(4..)?.split_first_chunk()?;
    let required = INDEPENDENT_BLOCKS | CONTENT_SIZE;
    if flags >> 6 != 1 || flags & (required | DICTIONARY) != required {
        return None;
    }
    let block_size = match sizes >> 4 & 7 {
        code @ 4..=7 => 1usize << (8 + 2 * code),
        _ => return None,
    };
    let (length, rest) = rest.split_first_chunk()?;
    let length = usize::try_from(u64::from_le_bytes(*length)).ok()?;
    if length / HIGHEST_RATIO > bytes.len() {
        return None;
    }
    // ヘッダーの検査値の 1 バイトを飛ばす。
    let blocks = split_blocks(rest.get(1..)?, flags & BLOCK_CHECKSUMS != 0)?;
    if blocks.len() != length.div_ceil(block_size) {
        return None;
    }
    let mut result = vec![0; length];
    let is_complete = result
        .par_chunks_mut(block_size)
        .zip(blocks)
        .all(|(output, block)| {
            if !block.is_stored {
                let written = lz4_flex::block::decompress_into(block.data, output);
                return written.is_ok_and(|length| length == output.len());
            }
            let fits = block.data.len() == output.len();
            if fits {
                output.copy_from_slice(block.data);
            }
            fits
        });
    is_complete.then_some(result)
}

fn split_blocks(mut rest: &[u8], has_checksums: bool) -> Option<Vec<Block<'_>>> {
    let mut blocks = Vec::new();
    loop {
        let (size, after) = rest.split_first_chunk()?;
        let size = u32::from_le_bytes(*size);
        if size == 0 {
            return Some(blocks);
        }
        let (data, after) = after.split_at_checked((size & !STORED) as usize)?;
        blocks.push(Block {
            data,
            is_stored: size & STORED != 0,
        });
        rest = after.get(if has_checksums { 4 } else { 0 }..)?;
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use lz4_flex::frame::{BlockMode, BlockSize, FrameEncoder, FrameInfo};

    use super::*;

    fn compress(data: &[u8], mode: BlockMode, has_size: bool) -> Vec<u8> {
        let info = FrameInfo::new()
            .block_mode(mode)
            .block_size(BlockSize::Max64KB)
            .content_checksum(true)
            .content_size(has_size.then_some(data.len() as u64));
        let mut encoder = FrameEncoder::with_frame_info(info, Vec::new());
        encoder.write_all(data).expect("メモリーへの書き込み");
        encoder.finish().expect("メモリーへの書き込み")
    }

    fn sample() -> Vec<u8> {
        // 縮むところと、縮まないところを混ぜる。
        let noise = (0..200_000u32).map(|at| (at.wrapping_mul(0x9e37_79b1) >> 13) as u8);
        noise.chain(std::iter::repeat_n(7, 150_000)).collect()
    }

    #[test]
    fn decompresses_independent_blocks_in_parallel() {
        let data = sample();
        let packed = compress(&data, BlockMode::Independent, true);
        assert_eq!(decompress_in_parallel(&packed), Some(data));
    }

    #[test]
    fn falls_back_for_other_frames() {
        let data = sample();
        for (mode, has_size) in [(BlockMode::Linked, true), (BlockMode::Independent, false)] {
            let packed = compress(&data, mode, has_size);
            assert_eq!(decompress_in_parallel(&packed), None);
            assert_eq!(decompress(packed).expect("展開できる"), data);
        }
    }

    #[test]
    fn reports_truncated_data() {
        let mut packed = compress(&sample(), BlockMode::Independent, true);
        packed.truncate(packed.len() / 2);
        assert!(decompress(packed).is_err());
    }
}
