//! ファイルごとの鍵を作り、内容を復号する。

use krkrz_xp3::{Cipher, Decryptor};

use crate::{Parameters, program::Expression};

const PROGRAM_COUNT: u32 = 0x80;

pub struct CxCipher {
    parameters: Parameters,
    programs: Vec<Expression>,
}

impl CxCipher {
    pub fn new(parameters: Parameters) -> Self {
        let programs = (0..PROGRAM_COUNT)
            .map(|seed| Expression::generate(seed, &parameters))
            .collect();
        Self { parameters, programs }
    }

    fn file_key(&self, hash: u32) -> FileKey {
        FileKey {
            split: u64::from((hash & self.parameters.split_mask) + self.parameters.split_offset),
            head: self.part_key(hash),
            tail: self.part_key(hash >> 16 ^ hash),
        }
    }

    fn part_key(&self, hash: u32) -> PartKey {
        let program = &self.programs[(hash % PROGRAM_COUNT) as usize];
        let argument = hash >> 7;
        let keys = program.evaluate(argument, &self.parameters.table);
        let positions = program.evaluate(!argument, &self.parameters.table);
        let [base, first_key, second_key, _] = keys.to_le_bytes();
        let first = u64::from(positions >> 16);
        let second = u64::from(positions & 0xffff);
        PartKey {
            base: base.max(1),
            extras: [
                (first, first_key),
                (second + u64::from(first == second), second_key),
            ],
        }
    }
}

impl Cipher for CxCipher {
    fn decryptor(&self, hash: u32) -> Box<dyn Decryptor> {
        Box::new(self.file_key(hash))
    }
}

/// `split` の前後で別の鍵を使う。
struct FileKey {
    split: u64,
    head: PartKey,
    tail: PartKey,
}

struct PartKey {
    base: u8,
    /// 追加で XOR するファイル内の位置と値。
    extras: [(u64, u8); 2],
}

impl Decryptor for FileKey {
    fn decrypt(&self, offset: u64, data: &mut [u8]) {
        let head_length = self.split.saturating_sub(offset).min(data.len() as u64);
        let (head, tail) = data.split_at_mut(head_length as usize);
        self.head.apply(offset, head);
        self.tail.apply(offset + head_length, tail);
    }
}

impl PartKey {
    fn apply(&self, offset: u64, data: &mut [u8]) {
        for byte in data.iter_mut() {
            *byte ^= self.base;
        }
        for (position, key) in self.extras {
            let index = position
                .checked_sub(offset)
                .and_then(|index| usize::try_from(index).ok());
            if let Some(byte) = index.and_then(|index| data.get_mut(index)) {
                *byte ^= key;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypting_in_pieces_matches_the_whole() {
        let cipher = CxCipher::new(Parameters {
            transform_order: [0, 1, 2, 3, 4, 5, 6, 7],
            combine_order: [0, 1, 2, 3, 4, 5],
            source_order: [0, 1, 2],
            split_mask: 0x1ff,
            split_offset: 100,
            table: Box::new(std::array::from_fn(|index| {
                (index as u32).wrapping_mul(0x9e37_79b9)
            })),
        });
        for hash in (0..500u32).map(|index| index.wrapping_mul(0x0123_4567)) {
            let key = cipher.decryptor(hash);
            let mut whole = vec![0; 70_000];
            key.decrypt(0, &mut whole);
            for size in [1, 7, 4096] {
                let mut pieces = vec![0; if size == 1 { 2_000 } else { whole.len() }];
                for (index, piece) in pieces.chunks_mut(size).enumerate() {
                    key.decrypt((index * size) as u64, piece);
                }
                assert!(pieces == whole[..pieces.len()], "{hash:08x} {size}");
            }
        }
    }
}
