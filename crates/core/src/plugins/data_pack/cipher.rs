//! データパックの暗号。ChaCha の鍵を、検査の種と、スクリプトの渡す値から作る。

use blake2::{
    Blake2sMac,
    digest::{Mac, consts::U32},
};
use krkrz_tjs2::{Error, Result};
use twox_hash::XxHash32;

const CONSTANTS: &[u8; 16] = b"expand 32-byte k";
const WORDS: usize = 16;

struct Cipher {
    state: [u32; WORDS],
    rounds: usize,
    /// 1 回の計算から作る区切りの数。2 つ目からは、直前の区切りを乱して作る。
    blocks: usize,
    /// 乱した結果が 0 になったときの代わりの値。
    substitute: u32,
}

fn quarter(state: &mut [u32; WORDS], [a, b, c, d]: [usize; 4]) {
    for (first, second) in [(16, 12), (8, 7)] {
        state[a] = state[a].wrapping_add(state[b]);
        state[d] = (state[d] ^ state[a]).rotate_left(first);
        state[c] = state[c].wrapping_add(state[d]);
        state[b] = (state[b] ^ state[c]).rotate_left(second);
    }
}

fn scramble(mut word: u32) -> u32 {
    word ^= word << 13;
    word ^= word >> 17;
    word ^ word << 5
}

impl Cipher {
    fn new(mode: i64, seed: u32, vector: &[u8]) -> Result<Self> {
        let (rounds, blocks) = match mode {
            1 => (8, 16),
            2 => (12, 8),
            3 => (20, 4),
            4 => (8, 1),
            5 => (12, 1),
            6 => (20, 1),
            _ => {
                return Err(Error::message(format!(
                    "データパックの暗号の方式 {mode} が不明です"
                )));
            }
        };
        let mut key = Blake2sMac::<U32>::new_from_slice(&seed.to_le_bytes())
            .map_err(|error| Error::message(error.to_string()))?;
        key.update(vector);
        let key = key.finalize().into_bytes();
        let hash = XxHash32::oneshot(seed, vector);
        let mut state = [0; WORDS];
        let words = CONSTANTS.as_chunks().0.iter().chain(key.as_chunks().0);
        for (word, bytes) in state.iter_mut().zip(words) {
            *word = u32::from_le_bytes(*bytes);
        }
        (state[14], state[15]) = (hash, seed);
        let substitute = [seed ^ hash, seed]
            .into_iter()
            .find(|value| *value != 0)
            .unwrap_or(u32::MAX);
        Ok(Self {
            state,
            rounds,
            blocks,
            substitute,
        })
    }

    fn next_words(&mut self) -> Vec<u32> {
        let mut mixed = self.state;
        for _ in 0..self.rounds / 2 {
            for column in 0..4 {
                quarter(&mut mixed, [column, column + 4, column + 8, column + 12]);
            }
            for column in 0..4 {
                let along = |row: usize| row * 4 + (column + row) % 4;
                quarter(&mut mixed, [along(0), along(1), along(2), along(3)]);
            }
        }
        let mut words: Vec<u32> = mixed
            .iter()
            .zip(self.state)
            .map(|(mixed, start)| mixed.wrapping_add(start))
            .collect();
        for index in 0..WORDS * (self.blocks - 1) {
            let word = scramble(words[index]);
            words.push(if word == 0 { self.substitute } else { word });
        }
        let counter = (u64::from(self.state[13]) << 32 | u64::from(self.state[12])) + 1;
        (self.state[12], self.state[13]) = (counter as u32, (counter >> 32) as u32);
        words
    }
}

/// 暗号を掛けるか、外す。
pub fn apply(bytes: &mut [u8], mode: i64, seed: u32, vector: &[u8]) -> Result<()> {
    let mut cipher = Cipher::new(mode, seed, vector)?;
    for block in bytes.chunks_mut(cipher.blocks * WORDS * 4) {
        let words = cipher.next_words();
        for (byte, mask) in block
            .iter_mut()
            .zip(words.iter().flat_map(|word| word.to_le_bytes()))
        {
            *byte ^= mask;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 8439 の 2.3.2 の例。
    #[test]
    fn computes_known_block() {
        let mut state = [0; WORDS];
        let key: Vec<u8> = (0..32).collect();
        for (word, bytes) in state
            .iter_mut()
            .zip(CONSTANTS.as_chunks().0.iter().chain(key.as_chunks().0))
        {
            *word = u32::from_le_bytes(*bytes);
        }
        state[12..].copy_from_slice(&[1, 0x0900_0000, 0x4a00_0000, 0]);
        let mut cipher = Cipher {
            state,
            rounds: 20,
            blocks: 2,
            substitute: 1,
        };
        let words = cipher.next_words();
        assert_eq!(words[..4], [0xe4e7_f110, 0x1559_3bd1, 0x1fdd_0f50, 0xc471_20a3]);
        assert_eq!((words.len(), words[16]), (32, scramble(words[0])));
        assert_eq!(cipher.state[12], 2);
    }

    #[test]
    fn restores_every_mode() {
        for mode in 1..=6 {
            let mut bytes = vec![7; 3000];
            apply(&mut bytes, mode, 5, b"vector").unwrap();
            assert!(bytes.windows(8).all(|part| part != [7; 8]));
            apply(&mut bytes, mode, 5, b"vector").unwrap();
            assert_eq!(bytes, [7; 3000]);
        }
        assert!(apply(&mut [0], 7, 5, b"").is_err());
    }
}
