//! TLG 画像の書き出し。

use std::{collections::HashMap, io};

use crate::{
    Bitmap,
    tlg::{BLOCK, GOLOMB_LENGTHS, WINDOW, filter_window, predicted},
};

const TLG5_ROWS: usize = 4;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 18 + 255;
/// 一致する場所を探す回数の上限。
const MAX_TRIES: usize = 48;
/// これより長い 0 の並びは、復号側が読めないので、数を直接書く。
const MAX_ZEROS: u32 = 24;

#[derive(Clone, Copy, PartialEq)]
pub enum Version {
    Tlg5,
    Tlg6,
}

/// 名前と値の組。
pub type Tags = [(String, String)];

/// 4096 バイトの窓を使う圧縮。窓は続けて使う。
struct Compressor {
    /// 初めの窓の後に、これまでの入力が続く。
    history: Vec<u8>,
    /// 先頭の 3 バイトが同じ、直前の場所。
    latest: HashMap<[u8; MIN_MATCH], usize>,
    earlier: Vec<Option<usize>>,
}

impl Compressor {
    fn new(window: [u8; WINDOW]) -> Self {
        Self {
            history: window.to_vec(),
            latest: HashMap::new(),
            earlier: vec![None; WINDOW],
        }
    }

    fn compress(&mut self, input: &[u8]) -> Vec<u8> {
        let mut output = Vec::new();
        let mut at = self.history.len();
        self.history.extend_from_slice(input);
        self.earlier.resize(self.history.len(), None);
        while at < self.history.len() {
            let flags_at = output.len();
            output.push(0);
            for bit in 0..8 {
                if at >= self.history.len() {
                    break;
                }
                let length = match self.find(at) {
                    Some((from, length)) => {
                        output[flags_at] |= 1 << bit;
                        let from = from % WINDOW;
                        let short = (length - MIN_MATCH).min(15);
                        output.extend([from as u8, (from >> 8 | short << 4) as u8]);
                        if short == 15 {
                            output.push((length - 18) as u8);
                        }
                        length
                    }
                    None => {
                        output.push(self.history[at]);
                        1
                    }
                };
                (at..at + length).for_each(|at| self.remember(at));
                at += length;
            }
        }
        output
    }

    fn key(&self, at: usize) -> Option<[u8; MIN_MATCH]> {
        self.history.get(at..at + MIN_MATCH)?.try_into().ok()
    }

    fn remember(&mut self, at: usize) {
        if let Some(key) = self.key(at) {
            self.earlier[at] = self.latest.insert(key, at);
        }
    }

    fn find(&self, at: usize) -> Option<(usize, usize)> {
        let rest = &self.history[at..(at + MAX_MATCH).min(self.history.len())];
        let places = std::iter::successors(self.latest.get(&self.key(at)?).copied(), |&from| {
            self.earlier[from]
        });
        let near = places.take_while(|&from| at - from < WINDOW).take(MAX_TRIES);
        let length = |from: usize| {
            self.history[from..]
                .iter()
                .zip(rest)
                .take_while(|(known, new)| known == new)
                .count()
        };
        near.map(|from| (from, length(from)))
            .max_by_key(|&(_, length)| length)
            .filter(|&(_, length)| length >= MIN_MATCH)
    }
}

fn put_u32(output: &mut Vec<u8>, value: usize) {
    output.extend((value as u32).to_le_bytes());
}

/// 1 ビット目から順に書く。
#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    position: usize,
}

impl BitWriter {
    fn put(&mut self, value: u32, count: u32) {
        for bit in 0..count {
            if self.position / 8 == self.bytes.len() {
                self.bytes.push(0);
            }
            self.bytes[self.position / 8] |= ((value >> bit & 1) as u8) << (self.position % 8);
            self.position += 1;
        }
    }

    fn put_zeros(&mut self, count: u32) {
        self.put(0, count);
        self.put(1, 1);
    }
}

fn encode_golomb(errors: &[u8]) -> BitWriter {
    let mut bits = BitWriter::default();
    bits.put(u32::from(errors.first().is_some_and(|&error| error != 0)), 1);
    let (mut column, mut total) = (3, 0usize);
    for run in errors.chunk_by(|left, right| (*left == 0) == (*right == 0)) {
        let width = run.len().ilog2();
        bits.put_zeros(width);
        bits.put(run.len() as u32, width);
        for &error in run.iter().filter(|&&error| error != 0) {
            let error = i32::from(error as i8);
            let value = if error > 0 {
                (error - 1) * 2 + 1
            } else {
                (-error - 1) * 2
            } as u32;
            let length = u32::from(GOLOMB_LENGTHS[total][column]);
            let high = value >> length;
            if high <= MAX_ZEROS {
                bits.put_zeros(high);
            } else {
                let start = (bits.position / 8 + 4) * 8;
                bits.put(0, (start - bits.position) as u32);
                bits.put(high, 8);
            }
            bits.put(value, length);
            total += (value >> 1) as usize;
            if column == 0 {
                column = 3;
                total >>= 1;
            } else {
                column -= 1;
            }
        }
    }
    bits
}

/// 色の成分どうしの相関を取り除く。`tlg::restore_color` の逆。
fn filter_color(filter: u8, pixel: u32) -> u32 {
    let [b, g, r, a] = pixel.to_le_bytes();
    let subtract = u8::wrapping_sub;
    let (blue, green, red) = match filter {
        0 => (b, g, r),
        1 => (subtract(b, g), g, subtract(r, g)),
        2 => (b, subtract(g, b), subtract(r, g)),
        3 => (subtract(b, g), subtract(g, r), r),
        4 => (subtract(b, r).wrapping_add(g), subtract(g, b), subtract(r, g)),
        5 => (subtract(b, r), subtract(g, b), r),
        6 => (subtract(b, g), g, r),
        7 => (b, subtract(g, b), r),
        8 => (b, g, subtract(r, g)),
        9 => (subtract(b, g), subtract(g, r), subtract(r, b).wrapping_add(g)),
        10 => (subtract(b, r), subtract(g, r), r),
        11 => (b, subtract(g, b), subtract(r, b)),
        12 => (b, subtract(g, r), subtract(r, b)),
        13 => (subtract(b, g).wrapping_add(r), subtract(g, r), subtract(r, b)),
        14 => (subtract(b, g), subtract(g, r).wrapping_add(b), subtract(r, b)),
        _ => (b, subtract(g, b.wrapping_mul(2)), subtract(r, b.wrapping_mul(2))),
    };
    u32::from_le_bytes([blue, green, red, a])
}

fn difference(left: u32, right: u32) -> u32 {
    let (left, right) = (left.to_le_bytes(), right.to_le_bytes());
    u32::from_le_bytes(std::array::from_fn(|channel| {
        left[channel].wrapping_sub(right[channel])
    }))
}

fn encode_5(image: &Bitmap, colors: usize) -> Vec<u8> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let mut output = b"TLG5.0\0raw\x1a".to_vec();
    output.push(colors as u8);
    [width, height, TLG5_ROWS]
        .iter()
        .for_each(|&value| put_u32(&mut output, value));
    let mut content = Vec::new();
    let mut compressor = Compressor::new([0; WINDOW]);
    for (block, rows) in image.pixels().chunks(width * TLG5_ROWS).enumerate() {
        let start = content.len();
        let mut planes = vec![Vec::with_capacity(rows.len()); colors];
        for (index, line) in rows.chunks(width).enumerate() {
            let y = block * TLG5_ROWS + index;
            let mut left = 0;
            for (x, &pixel) in line.iter().enumerate() {
                let upper = if y == 0 {
                    0
                } else {
                    image.pixels()[(y - 1) * width + x]
                };
                let vertical = difference(pixel, upper);
                let delta = filter_color(1, difference(vertical, left)).to_le_bytes();
                left = vertical;
                planes
                    .iter_mut()
                    .zip(delta)
                    .for_each(|(plane, value)| plane.push(value));
            }
        }
        for plane in planes {
            let compressed = compressor.compress(&plane);
            content.push(0);
            put_u32(&mut content, compressed.len());
            content.extend(compressed);
        }
        let length = content.len() - start;
        put_u32(&mut output, length);
    }
    output.extend(content);
    output
}

/// 最も小さくなりそうな予測と色の変換を選び、番号と誤差を返す。
fn encode_block(
    image: &Bitmap,
    left: usize,
    top: usize,
    columns: usize,
    rows: usize,
    initial: u32,
) -> (u8, Vec<u32>) {
    let width = image.width() as usize;
    let pixel = |x: usize, y: usize| image.pixels()[y * width + x];
    let mut best = (u64::MAX, 0, Vec::new());
    for is_average in [false, true] {
        let mut errors = Vec::with_capacity(columns * rows);
        for y in top..top + rows {
            for x in left..left + columns {
                let before = if x == 0 { initial } else { pixel(x - 1, y) };
                let upper = if y == 0 { initial } else { pixel(x, y - 1) };
                let upper_left = if x == 0 || y == 0 {
                    initial
                } else {
                    pixel(x - 1, y - 1)
                };
                errors.push(difference(
                    pixel(x, y),
                    predicted(before, upper, upper_left, is_average),
                ));
            }
        }
        for filter in 0..16u8 {
            let filtered: Vec<u32> = errors.iter().map(|&error| filter_color(filter, error)).collect();
            let cost = |error: &u32| {
                error
                    .to_le_bytes()
                    .iter()
                    .map(|&value| u64::from((value as i8).unsigned_abs()))
                    .sum::<u64>()
            };
            let cost = filtered.iter().map(cost).sum();
            if cost < best.0 {
                best = (cost, filter << 1 | u8::from(is_average), filtered);
            }
        }
    }
    (best.1, best.2)
}

fn encode_6(image: &Bitmap, colors: usize) -> Vec<u8> {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let initial = if colors == 3 { 0xff00_0000 } else { 0 };
    let mut filters = Vec::new();
    let mut content = Vec::new();
    let mut longest = 0;
    for top in (0..height).step_by(BLOCK) {
        let rows = BLOCK.min(height - top);
        let mut planes = vec![vec![0u8; rows * width]; colors];
        for (column, left) in (0..width).step_by(BLOCK).enumerate() {
            let columns = BLOCK.min(width - left);
            let (filter, errors) = encode_block(image, left, top, columns, rows, initial);
            filters.push(filter);
            for (index, error) in errors.into_iter().enumerate() {
                let (x, row) = (index % columns, index / columns);
                // 奇数番目のブロックは下から、奇数行は右から並べる。
                let line = if column % 2 == 1 { rows - 1 - row } else { row };
                let x = if (top + row) % 2 == 0 { x } else { columns - 1 - x };
                let to = left * rows + line * columns + x;
                planes
                    .iter_mut()
                    .zip(error.to_le_bytes())
                    .for_each(|(plane, value)| plane[to] = value);
            }
        }
        for plane in planes {
            let bits = encode_golomb(&plane);
            longest = longest.max(bits.position);
            put_u32(&mut content, bits.position);
            content.extend(bits.bytes);
        }
    }
    let mut output = b"TLG6.0\0raw\x1a".to_vec();
    output.extend([colors as u8, 0, 0, 0]);
    [width, height, longest]
        .iter()
        .for_each(|&value| put_u32(&mut output, value));
    let filters = Compressor::new(filter_window()).compress(&filters);
    put_u32(&mut output, filters.len());
    output.extend(filters);
    output.extend(content);
    output
}

pub fn encode(image: &Bitmap, version: Version, with_alpha: bool, tags: &Tags) -> io::Result<Vec<u8>> {
    if image.bounds().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "大きさのない画像は保存できません",
        ));
    }
    let opaque;
    let image = if with_alpha {
        image
    } else {
        let pixels = image.pixels().iter().map(|pixel| pixel | 0xff00_0000).collect();
        opaque = Bitmap::from_pixels(image.width(), image.height(), pixels);
        &opaque
    };
    let colors = if with_alpha { 4 } else { 3 };
    let raw = match version {
        Version::Tlg5 => encode_5(image, colors),
        Version::Tlg6 => encode_6(image, colors),
    };
    if tags.is_empty() {
        return Ok(raw);
    }
    let mut output = b"TLG0.0\0sds\x1a".to_vec();
    put_u32(&mut output, raw.len());
    output.extend(raw);
    let content: String = tags
        .iter()
        .map(|(name, value)| format!("{}:{name}={}:{value},", name.len(), value.len()))
        .collect();
    output.extend(b"tags");
    put_u32(&mut output, content.len());
    output.extend(content.into_bytes());
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tlg::decode;

    /// なだらかな部分と、細かく変わる部分のある画像。
    fn sample(width: i32, height: i32) -> Bitmap {
        let mut seed = 1u32;
        let pixels = (0..width * height).map(|index| {
            let (x, y) = ((index % width) as u32, (index / width) as u32);
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if x > 20 {
                seed
            } else {
                (x * 7) << 24 | (y * 3) << 16 | (x * 2) << 8 | y
            }
        });
        Bitmap::from_pixels(width, height, pixels.collect())
    }

    #[test]
    fn round_trips() {
        let tags = [("mode".to_owned(), "alpha".to_owned())];
        for (width, height) in [(1, 1), (7, 5), (43, 37), (64, 16)] {
            let image = sample(width, height);
            for version in [Version::Tlg5, Version::Tlg6] {
                let decoded = decode(&encode(&image, version, true, &tags).unwrap()).unwrap();
                assert!(decoded.bitmap.pixels() == image.pixels(), "{width}x{height}");
                assert_eq!(decoded.tags["mode"], "alpha");
                let decoded = decode(&encode(&image, version, false, &[]).unwrap()).unwrap();
                let expected: Vec<u32> = image.pixels().iter().map(|pixel| pixel | 0xff00_0000).collect();
                assert!(
                    decoded.bitmap.pixels() == expected && !decoded.has_alpha,
                    "{width}x{height}"
                );
            }
        }
    }
}
