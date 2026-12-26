//! 本体の、TLG の展開に使う関数。式は、本体の C 版と同じ。

use krkrz_tjs2::Result;

use super::rows::{count, longs, read, write, write_longs};
use crate::runtime::{Arguments, HostFunction, Runtime, with};

/// ゴロム符号の下位の桁数は、この数の値の和ごとに選び直す。
const GOLOMB_COUNT: usize = 4;
/// TLG6 の横のブロックの画素数。
const BLOCK: i32 = 8;

fn byte(runtime: &mut Runtime, address: u32) -> u8 {
    runtime.memory().slice(address, 1).map_or(0, |bytes| bytes[0])
}

/// 3 色か 4 色の平面を、左と上の画素との差から戻して並べる。
fn compose_colors<const COLORS: usize>(a: &mut Arguments) -> Result<u64> {
    let (dest, upper, planes, width) = (a.long(), a.long(), a.long(), count(a));
    let planes: Vec<Vec<u8>> = longs(planes, COLORS)
        .into_iter()
        .map(|plane| read(plane, width))
        .collect();
    let upper = read(upper, width * 4);
    let mut left = [0_u8; 4];
    let pixels = (0..width).map(|x| {
        let mut color: [u8; 4] = std::array::from_fn(|part| planes.get(part).map_or(0, |p| p[x]));
        color[0] = color[0].wrapping_add(color[1]);
        color[2] = color[2].wrapping_add(color[1]);
        for part in 0..COLORS {
            left[part] = left[part].wrapping_add(color[part]);
        }
        let mut pixel: [u8; 4] = std::array::from_fn(|part| left[part].wrapping_add(upper[x * 4 + part]));
        if COLORS == 3 {
            pixel[3] = 255;
        }
        u32::from_le_bytes(pixel)
    });
    write_longs(dest, pixels)
}

/// TLG5 の LZSS を展開して、辞書の次の位置を返す。
fn decompress_slide(a: &mut Arguments) -> Result<u64> {
    let (dest, source, size, text, start) = (a.long(), a.long(), count(a), a.long(), a.long());
    // 本体と同じく、終わりをまたぐ組は、続きのバイトを読む。
    let (input, mut dictionary) = (read(source, size + 3), read(text, 4096));
    let (mut at, mut next, mut flags) = (0, start as usize & 0xfff, 0_u32);
    let mut output = Vec::new();
    let take = |at: &mut usize| {
        let value = input.get(*at).copied().unwrap_or(0);
        *at += 1;
        value
    };
    while at < size {
        flags >>= 1;
        if flags & 0x100 == 0 {
            flags = u32::from(take(&mut at)) | 0xff00;
        }
        let (position, length) = if flags & 1 != 0 {
            let (low, high) = (usize::from(take(&mut at)), usize::from(take(&mut at)));
            let mut length = (high >> 4) + 3;
            if length == 18 {
                length += usize::from(take(&mut at));
            }
            (Some(low | (high & 0xf) << 8), length)
        } else {
            (None, 1)
        };
        let literal = position.is_none().then(|| take(&mut at));
        for offset in 0..length {
            let value = match position {
                Some(position) => dictionary[(position + offset) & 0xfff],
                None => literal.unwrap_or(0),
            };
            output.push(value);
            dictionary[next] = value;
            next = (next + 1) & 0xfff;
        }
    }
    write(dest, &output)?;
    write(text, &dictionary)?;
    Ok(next as u64)
}

/// 下の桁から読むビットの並び。
struct Bits {
    address: u32,
    position: u32,
}

impl Bits {
    fn peek(&self, runtime: &mut Runtime) -> u32 {
        runtime.memory().long(self.address) >> self.position
    }

    fn skip(&mut self, count: u32) {
        let position = self.position + count;
        self.address = self.address.wrapping_add(position >> 3);
        self.position = position & 7;
    }

    /// 0 の並びの後の 1 までを読み、0 の数を返す。
    fn zeros(&mut self, runtime: &mut Runtime) -> u32 {
        let mut zeros = 0;
        loop {
            let low = self.peek(runtime) & 0xfff;
            if low != 0 {
                let run = low.trailing_zeros();
                self.skip(run + 1);
                return zeros + run;
            }
            self.skip(12);
            zeros += 12;
            // 壊れたデータ。
            if zeros > 32 {
                return zeros;
            }
        }
    }
}

/// 直前の値の和 `sum` と、残りの数 `left` から決まる、下位の桁数。
fn golomb_bits(sum: u32, left: usize) -> u32 {
    /// 桁数ごとの、和の種類の数。
    const RUNS: [[u16; 9]; GOLOMB_COUNT] = [
        [3, 7, 15, 27, 63, 108, 223, 448, 130],
        [3, 5, 13, 24, 51, 95, 192, 384, 257],
        [2, 5, 12, 21, 39, 86, 155, 320, 384],
        [2, 3, 9, 18, 33, 61, 129, 258, 511],
    ];
    let mut end = 0;
    for (bits, run) in RUNS[left].iter().enumerate() {
        end += u32::from(*run);
        if sum < end {
            return bits as u32;
        }
    }
    8
}

/// 引数は、値の出力先、画素の数、ビットの並び。4 バイトごとに 1 つの値を書く。`FIRST` は、残りの 3 バイトを 0 にする。
fn golomb_values<const FIRST: bool>(a: &mut Arguments) -> Result<u64> {
    let (dest, length, source) = (a.long(), count(a), a.long());
    let mut values = if FIRST {
        vec![0; length * 4]
    } else {
        read(dest, length * 4)
    };
    with(|runtime| {
        let mut bits = Bits {
            address: source,
            position: 1,
        };
        let mut is_zero_run = byte(runtime, source) & 1 == 0;
        let (mut left, mut sum, mut index) = (GOLOMB_COUNT - 1, 0_u32, 0);
        while index < length {
            let width = bits.zeros(runtime).min(31);
            let run = (1_u32 << width) + (bits.peek(runtime) & ((1 << width) - 1));
            bits.skip(width);
            for _ in 0..run.min((length - index) as u32) {
                let value = if is_zero_run {
                    0
                } else {
                    let low_bits = golomb_bits(sum, left);
                    let mut head = bits.peek(runtime);
                    let high = if head != 0 {
                        let high = bits.zeros(runtime);
                        head = bits.peek(runtime);
                        high
                    } else {
                        // 上位の値が大きいときは、1 バイトにそのまま書かれる。
                        bits.address = bits.address.wrapping_add(5);
                        bits.position = 0;
                        head = bits.peek(runtime);
                        byte(runtime, bits.address.wrapping_sub(1)).into()
                    };
                    let coded = high.wrapping_shl(low_bits) + (head & ((1 << low_bits) - 1));
                    let sign = (coded & 1).wrapping_sub(1);
                    sum = sum.wrapping_add(coded >> 1);
                    bits.skip(low_bits);
                    if left == 0 {
                        sum >>= 1;
                        left = GOLOMB_COUNT - 1;
                    } else {
                        left -= 1;
                    }
                    ((coded >> 1) ^ sign).wrapping_add(sign).wrapping_add(1) as u8
                };
                values[index * 4] = value;
                index += 1;
            }
            is_zero_run = !is_zero_run;
        }
    });
    write(dest, &values)
}

/// バイトごとに、桁上がりを捨てて足す。
fn add_bytes(first: u32, second: u32) -> u32 {
    let carry = (((first & second) << 1).wrapping_add((first ^ second) & 0xfefe_fefe)) & 0x0101_0100;
    first.wrapping_add(second).wrapping_sub(carry)
}

/// バイトごとに、`first > second` の位置を 0xff にする。
fn greater_bytes(first: u32, second: u32) -> u32 {
    let rest = !second;
    let carry = ((first & rest) + (((first ^ rest) >> 1) & 0x7f7f_7f7f)) & 0x8080_8080;
    (carry >> 7).wrapping_add(0x7f7f_7f7f) ^ 0x7f7f_7f7f
}

/// 左、上、左上の画素から、バイトごとに中央値の予測をする。
fn median(left: u32, upper: u32, corner: u32) -> u32 {
    let swap = (left ^ upper) & greater_bytes(left, upper);
    let (low, high) = (swap ^ left, swap ^ upper);
    let (above, below) = (greater_bytes(corner, high), greater_bytes(low, corner));
    let middle = !(above | below);
    (above & low)
        | (below & high)
        | ((high & middle).wrapping_sub(corner & middle)).wrapping_add(low & middle)
}

fn rounded_average(first: u32, second: u32) -> u32 {
    let differ = first ^ second;
    (first & second)
        .wrapping_add((differ & 0xfefe_fefe) >> 1)
        .wrapping_add(differ & 0x0101_0101)
}

/// 色の相関を戻す。`kind` は 0〜15。
fn correlated(kind: u8, value: u32) -> u32 {
    let [b, g, r, a] = value.to_le_bytes().map(u32::from);
    let (blue, green, red) = match kind {
        0 => (b, g, r),
        1 => (b + g, g, r + g),
        2 => (b, g + b, r + b + g),
        3 => (b + r + g, g + r, r),
        4 => (b + r, g + b + r, r + b + r + g),
        5 => (b + r, g + b + r, r),
        6 => (b + g, g, r),
        7 => (b, g + b, r),
        8 => (b, g, r + g),
        9 => (b + g + r + b, g + r + b, r + b),
        10 => (b + r, g + r, r),
        11 => (b, g + b, r + b),
        12 => (b, g + r + b, r + b),
        13 => (b + g, g + r + b + g, r + b + g),
        14 => (b + g + r, g + r, r + b + g + r),
        _ => (b, g + (b << 1), r + (b << 1)),
    };
    (red & 0xff) << 16 | (green & 0xff) << 8 | blue & 0xff | a << 24
}

/// 1 行分の引数。
struct Line {
    previous: u32,
    current: u32,
    width: i32,
    filters: u32,
    block_skip: i32,
    source: u32,
    initial: u32,
    odd_skip: i32,
    direction: i32,
}

impl Line {
    fn decode(&self, runtime: &mut Runtime, start: i32, end: i32) {
        let at = |base: u32, index: i32| base.wrapping_add_signed(index.wrapping_mul(4));
        let mut x = start * BLOCK;
        let (mut left, mut corner) = if start != 0 {
            let memory = runtime.memory();
            (
                memory.long(at(self.current, x - 1)),
                memory.long(at(self.previous, x - 1)),
            )
        } else {
            (self.initial, self.initial)
        };
        let step = if self.direction & 1 != 0 { 1 } else { -1 };
        let mut input = self.block_skip * start;
        for block in start..end {
            let width = (self.width - block * BLOCK).min(BLOCK);
            if step == -1 {
                input += width - 1;
            }
            if block & 1 != 0 {
                input += self.odd_skip * width;
            }
            let filter = byte(runtime, self.filters.wrapping_add_signed(block));
            if filter >= 32 {
                return;
            }
            for _ in 0..width.max(0) {
                let memory = runtime.memory();
                let upper = memory.long(at(self.previous, x));
                let error = correlated(filter >> 1, memory.long(at(self.source, input)));
                let predicted = if filter & 1 == 0 {
                    median(left, upper, corner)
                } else {
                    rounded_average(left, upper)
                };
                left = add_bytes(predicted, error);
                corner = upper;
                memory.write_all(at(self.current, x), &left.to_le_bytes());
                x += 1;
                input += step;
            }
            input += if step == 1 {
                self.block_skip - width
            } else {
                self.block_skip + 1
            };
            if block & 1 != 0 {
                input -= self.odd_skip * width;
            }
        }
    }
}

/// `RANGE` なら、展開するブロックの範囲を引数に取る。
fn decode_line<const RANGE: bool>(a: &mut Arguments) -> Result<u64> {
    let (previous, current, width) = (a.long(), a.long(), a.int());
    let (start, end) = if RANGE { (a.int(), a.int()) } else { (0, a.int()) };
    let line = Line {
        previous,
        current,
        width,
        filters: a.long(),
        block_skip: a.int(),
        source: a.long(),
        initial: a.long(),
        odd_skip: a.int(),
        direction: a.int(),
    };
    with(|runtime| line.decode(runtime, start, end));
    Ok(0)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    (
        "void ::TVPTLG5ComposeColors3To4(tjs_uint8 *,const tjs_uint8 *,tjs_uint8 * const *,tjs_int)",
        compose_colors::<3>,
    ),
    (
        "void ::TVPTLG5ComposeColors4To4(tjs_uint8 *,const tjs_uint8 *,tjs_uint8 * const *,tjs_int)",
        compose_colors::<4>,
    ),
    (
        "tjs_int ::TVPTLG5DecompressSlide(tjs_uint8 *,const tjs_uint8 *,tjs_int,tjs_uint8 *,tjs_int)",
        decompress_slide,
    ),
    (
        "void ::TVPTLG6DecodeGolombValuesForFirst(tjs_int8 *,tjs_int,tjs_uint8 *)",
        golomb_values::<true>,
    ),
    (
        "void ::TVPTLG6DecodeGolombValues(tjs_int8 *,tjs_int,tjs_uint8 *)",
        golomb_values::<false>,
    ),
    (
        "void ::TVPTLG6DecodeLine(tjs_uint32 *,tjs_uint32 *,tjs_int,tjs_int,tjs_uint8 *,tjs_int,tjs_uint32 *,tjs_uint32,tjs_int,tjs_int)",
        decode_line::<false>,
    ),
    (
        "void ::TVPTLG6DecodeLineGeneric(tjs_uint32 *,tjs_uint32 *,tjs_int,tjs_int,tjs_int,tjs_uint8 *,tjs_int,tjs_uint32 *,tjs_uint32,tjs_int,tjs_int)",
        decode_line::<true>,
    ),
];
