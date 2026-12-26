//! 吉里吉里独自の可逆圧縮画像 TLG。

use std::{collections::HashMap, io, sync::LazyLock};

use crate::Bitmap;

pub(crate) const WINDOW: usize = 4096;
pub(crate) const BLOCK: usize = 8;

pub struct Tlg {
    pub bitmap: Bitmap,
    pub has_alpha: bool,
    /// 画像に付けられた名前と値の組。
    pub tags: HashMap<String, String>,
}

fn broken(reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("TLG 画像が壊れています: {reason}"),
    )
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        let (taken, rest) = self
            .0
            .split_at_checked(count)
            .ok_or_else(|| broken("途中で終わっています"))?;
        self.0 = rest;
        Ok(taken)
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> io::Result<usize> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("4 バイト")) as usize)
    }
}

pub fn is_tlg(bytes: &[u8]) -> bool {
    [b"TLG0.0\0sds\x1a", b"TLG5.0\0raw\x1a", b"TLG6.0\0raw\x1a"]
        .iter()
        .any(|mark| bytes.starts_with(&mark[..]))
}

/// 展開せずに分かる、幅、高さ、成分の数。
pub fn header(bytes: &[u8]) -> io::Result<(i32, i32, u8)> {
    let bytes = if bytes.starts_with(b"TLG0.0") {
        bytes.get(15..).unwrap_or_default()
    } else {
        bytes
    };
    let mut reader = Reader(bytes);
    let version = reader.take(11)?[3];
    let colors = reader.u8()?;
    if version == b'6' {
        reader.take(3)?;
    }
    Ok((reader.u32()? as i32, reader.u32()? as i32, colors))
}

/// 画像の部分と、付けられた注記。
fn split(bytes: &[u8]) -> io::Result<(&[u8], HashMap<String, String>)> {
    let mut tags = HashMap::new();
    let mut image = bytes;
    if bytes.starts_with(b"TLG0.0\0sds\x1a") {
        let mut reader = Reader(&bytes[11..]);
        let length = reader.u32()?;
        image = reader.take(length)?;
        while reader.0.len() >= 8 {
            let name = reader.take(4)?;
            let length = reader.u32()?;
            let content = reader.take(length.min(reader.0.len()))?;
            if name == b"tags" {
                read_tags(content, &mut tags);
            }
        }
    }
    Ok((image, tags))
}

/// 画像に付けられた注記だけを読む。
pub fn tags(bytes: &[u8]) -> io::Result<HashMap<String, String>> {
    split(bytes).map(|(_, tags)| tags)
}

pub fn decode(bytes: &[u8]) -> io::Result<Tlg> {
    let (image, tags) = split(bytes)?;
    let mut reader = Reader(image);
    let (bitmap, colors) = match reader.take(11)? {
        b"TLG5.0\0raw\x1a" => decode_5(&mut reader)?,
        b"TLG6.0\0raw\x1a" => decode_6(&mut reader)?,
        _ => return Err(broken("対応していない版です")),
    };
    Ok(Tlg {
        bitmap,
        has_alpha: colors == 4,
        tags,
    })
}

/// `長さ:名前=長さ:値,` の繰り返し。
fn read_tags(mut content: &[u8], tags: &mut HashMap<String, String>) {
    let mut item = |end: u8| -> Option<String> {
        let colon = content.iter().position(|&byte| byte == b':')?;
        let length: usize = std::str::from_utf8(&content[..colon]).ok()?.parse().ok()?;
        let text = content.get(colon + 1..colon + 1 + length)?;
        content = content.get(colon + 1 + length..)?.strip_prefix(&[end])?;
        Some(String::from_utf8_lossy(text).into_owned())
    };
    while let Some(name) = item(b'=') {
        let Some(value) = item(b',') else { break };
        tags.insert(name, value);
    }
}

/// 4096 バイトの窓を使う展開。`position` は窓の書き込み位置で、続けて使う。
fn decompress(
    input: &[u8],
    output: &mut Vec<u8>,
    window: &mut [u8; WINDOW],
    position: &mut usize,
) -> io::Result<()> {
    let mut reader = Reader(input);
    let mut flags = 0u32;
    while !reader.0.is_empty() {
        flags >>= 1;
        if flags & 0x100 == 0 {
            flags = u32::from(reader.u8()?) | 0xff00;
            if reader.0.is_empty() {
                break;
            }
        }
        if flags & 1 == 0 {
            let byte = reader.u8()?;
            output.push(byte);
            window[*position] = byte;
            *position = (*position + 1) % WINDOW;
            continue;
        }
        let [low, high] = *reader.take(2)? else {
            unreachable!()
        };
        let mut from = usize::from(low) | usize::from(high & 0xf) << 8;
        let mut length = usize::from(high >> 4) + 3;
        if length == 18 {
            length += usize::from(reader.u8()?);
        }
        for _ in 0..length {
            let byte = window[from];
            output.push(byte);
            window[*position] = byte;
            from = (from + 1) % WINDOW;
            *position = (*position + 1) % WINDOW;
        }
    }
    Ok(())
}

fn check_size(width: usize, height: usize) -> io::Result<()> {
    if width == 0 || height == 0 || width > 0x8000 || height > 0x8000 {
        return Err(broken("大きさが正しくありません"));
    }
    Ok(())
}

fn decode_5(reader: &mut Reader) -> io::Result<(Bitmap, u8)> {
    let colors = reader.u8()?;
    let (width, height, block_height) = (reader.u32()?, reader.u32()?, reader.u32()?);
    check_size(width, height)?;
    if !matches!(colors, 3 | 4) || block_height == 0 {
        return Err(broken("対応していない形式です"));
    }
    reader.take(height.div_ceil(block_height) * 4)?;
    let mut window = [0; WINDOW];
    let mut position = 0;
    let mut planes = vec![Vec::new(); usize::from(colors)];
    let mut pixels = vec![0u32; width * height];
    for top in (0..height).step_by(block_height) {
        let rows = block_height.min(height - top);
        for plane in &mut planes {
            plane.clear();
            let is_raw = reader.u8()? != 0;
            let length = reader.u32()?;
            let content = reader.take(length)?;
            if is_raw {
                plane.extend_from_slice(content);
            } else {
                decompress(content, plane, &mut window, &mut position)?;
            }
            if plane.len() < rows * width {
                return Err(broken("画素が足りません"));
            }
        }
        for row in 0..rows {
            let (above, line) = pixels.split_at_mut((top + row) * width);
            let above = above.len().checked_sub(width).map(|start| &above[start..]);
            let plane = |index: usize| &planes[index][row * width..][..width];
            let (blue, green, red) = (plane(0), plane(1), plane(2));
            let alpha = (colors == 4).then(|| plane(3));
            let mut sum = [0u8; 4];
            for x in 0..width {
                let green = green[x];
                let delta = [
                    blue[x].wrapping_add(green),
                    green,
                    red[x].wrapping_add(green),
                    alpha.map_or(0, |alpha| alpha[x]),
                ];
                let upper = above.map_or([0; 4], |above| above[x].to_le_bytes());
                let mut color = [0; 4];
                for channel in 0..4 {
                    sum[channel] = sum[channel].wrapping_add(delta[channel]);
                    color[channel] = sum[channel].wrapping_add(upper[channel]);
                }
                if colors == 3 {
                    color[3] = 0xff;
                }
                line[x] = u32::from_le_bytes(color);
            }
        }
    }
    Ok((Bitmap::from_pixels(width as i32, height as i32, pixels), colors))
}

/// 誤差の大きさの合計から、ゴロム符号の長さを決める表。
pub(crate) static GOLOMB_LENGTHS: LazyLock<Vec<[u8; 4]>> = LazyLock::new(|| {
    const RUNS: [[usize; 9]; 4] = [
        [3, 7, 15, 27, 63, 108, 223, 448, 130],
        [3, 5, 13, 24, 51, 95, 192, 384, 257],
        [2, 5, 12, 21, 39, 86, 155, 320, 384],
        [2, 3, 9, 18, 33, 61, 129, 258, 511],
    ];
    let mut table = vec![[0; 4]; 1024];
    for (column, runs) in RUNS.iter().enumerate() {
        let lengths = runs
            .iter()
            .enumerate()
            .flat_map(|(length, &run)| std::iter::repeat_n(length as u8, run));
        table
            .iter_mut()
            .zip(lengths)
            .for_each(|(row, length)| row[column] = length);
    }
    table
});

/// 下位から読むビット列。
struct Bits<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Bits<'_> {
    fn peek(&self) -> u32 {
        let start = self.position >> 3;
        let mut word = [0; 4];
        if let Some(bytes) = self.bytes.get(start..start + 4) {
            word.copy_from_slice(bytes);
        } else {
            let rest = self.bytes.get(start..).unwrap_or_default();
            word[..rest.len()].copy_from_slice(rest);
        }
        u32::from_le_bytes(word) >> (self.position & 7)
    }

    /// 次の 1 までの 0 の数。1 も読み飛ばす。
    fn zeros(&mut self) -> io::Result<u32> {
        let mut count = 0;
        loop {
            let found = self.peek().trailing_zeros().min(24);
            count += found;
            self.position += found as usize;
            if found < 24 {
                self.position += 1;
                return Ok(count);
            }
            if self.position >> 3 >= self.bytes.len() {
                return Err(broken("符号が途中で終わっています"));
            }
        }
    }

    fn take(&mut self, count: u32) -> u32 {
        let value = self.peek() & ((1 << count) - 1);
        self.position += count as usize;
        value
    }
}

/// `pixels` の `shift` ビット目からの 1 成分を復号する。
fn decode_golomb(bytes: &[u8], pixels: &mut [u32], shift: u32) -> io::Result<()> {
    let lengths = &*GOLOMB_LENGTHS;
    let mut bits = Bits { bytes, position: 1 };
    let mut is_zero = bytes.first().is_none_or(|first| first & 1 == 0);
    let (mut column, mut total) = (3, 0usize);
    let mut index = 0;
    while index < pixels.len() {
        let width = bits.zeros()?;
        if width > 24 {
            return Err(broken("繰り返しが長すぎます"));
        }
        let count = (1usize << width) + bits.take(width) as usize;
        let run = pixels
            .get_mut(index..index + count)
            .ok_or_else(|| broken("画素が多すぎます"))?;
        index += count;
        if !is_zero {
            for pixel in run {
                let length = lengths.get(total).ok_or_else(|| broken("誤差が大きすぎます"))?[column];
                let high = if bits.peek() != 0 {
                    bits.zeros()?
                } else {
                    // 0 が長く続くときは、4 バイトの後に数が直接書かれている。
                    let start = (bits.position >> 3) + 4;
                    bits.position = (start + 1) * 8;
                    u32::from(
                        *bytes
                            .get(start)
                            .ok_or_else(|| broken("符号が途中で終わっています"))?,
                    )
                };
                let value = (high << length) + bits.take(u32::from(length));
                let magnitude = value >> 1;
                let error = if value & 1 == 0 { !magnitude } else { magnitude + 1 };
                *pixel |= (error & 0xff) << shift;
                total += magnitude as usize;
                if column == 0 {
                    column = 3;
                    total >>= 1;
                } else {
                    column -= 1;
                }
            }
        }
        is_zero = !is_zero;
    }
    Ok(())
}

/// 色の成分どうしの相関を元に戻す。
#[inline(always)]
fn restore_color(filter: u8, pixel: u32) -> u32 {
    let [b, g, r, a] = pixel.to_le_bytes();
    let add = |values: &[u8]| values.iter().fold(0u8, |sum, &value| sum.wrapping_add(value));
    let (blue, green, red) = match filter {
        0 => (b, g, r),
        1 => (add(&[b, g]), g, add(&[r, g])),
        2 => (b, add(&[g, b]), add(&[r, b, g])),
        3 => (add(&[b, r, g]), add(&[g, r]), r),
        4 => (add(&[b, r]), add(&[g, b, r]), add(&[r, b, r, g])),
        5 => (add(&[b, r]), add(&[g, b, r]), r),
        6 => (add(&[b, g]), g, r),
        7 => (b, add(&[g, b]), r),
        8 => (b, g, add(&[r, g])),
        9 => (add(&[b, g, r, b]), add(&[g, r, b]), add(&[r, b])),
        10 => (add(&[b, r]), add(&[g, r]), r),
        11 => (b, add(&[g, b]), add(&[r, b])),
        12 => (b, add(&[g, r, b]), add(&[r, b])),
        13 => (add(&[b, g]), add(&[g, r, b, g]), add(&[r, b, g])),
        14 => (add(&[b, g, r]), add(&[g, r]), add(&[r, b, g, r])),
        _ => (b, add(&[g, b, b]), add(&[r, b, b])),
    };
    u32::from_le_bytes([blue, green, red, a])
}

/// 左、上、左上の画素からの予測。
#[inline(always)]
pub(crate) fn predicted(left: u32, upper: u32, upper_left: u32, is_average: bool) -> u32 {
    let (a, b, c) = (left.to_le_bytes(), upper.to_le_bytes(), upper_left.to_le_bytes());
    u32::from_le_bytes(std::array::from_fn(|channel| {
        let (a, b, c) = (a[channel], b[channel], c[channel]);
        if is_average {
            (u16::from(a) + u16::from(b)).div_ceil(2) as u8
        } else {
            let (low, high) = (a.min(b), a.max(b));
            if c >= high {
                low
            } else if c < low {
                high
            } else {
                a.wrapping_add(b).wrapping_sub(c)
            }
        }
    }))
}

#[inline(always)]
fn add_error(pixel: u32, error: u32) -> u32 {
    let (pixel, error) = (pixel.to_le_bytes(), error.to_le_bytes());
    u32::from_le_bytes(std::array::from_fn(|channel| {
        pixel[channel].wrapping_add(error[channel])
    }))
}

/// ブロックの情報を圧縮するときの、初めの窓。
pub(crate) fn filter_window() -> [u8; WINDOW] {
    std::array::from_fn(|index| if index % 8 < 4 { index / 128 } else { index / 8 % 16 } as u8)
}

fn decode_6(reader: &mut Reader) -> io::Result<(Bitmap, u8)> {
    let colors = reader.u8()?;
    if !matches!(colors, 1 | 3 | 4) || reader.take(3)? != [0; 3] {
        return Err(broken("対応していない形式です"));
    }
    let (width, height) = (reader.u32()?, reader.u32()?);
    check_size(width, height)?;
    reader.u32()?;
    let columns = width.div_ceil(BLOCK);
    let mut window = filter_window();
    let mut filters = Vec::with_capacity(columns * height.div_ceil(BLOCK));
    let length = reader.u32()?;
    decompress(reader.take(length)?, &mut filters, &mut window, &mut 0)?;
    if filters.len() < columns * height.div_ceil(BLOCK) {
        return Err(broken("ブロックの情報が足りません"));
    }

    let initial = if colors == 3 { 0xff00_0000 } else { 0 };
    let mut pixels = vec![0u32; width * height];
    let mut previous = vec![initial; width];
    let mut errors = Vec::new();
    for (block_row, top) in (0..height).step_by(BLOCK).enumerate() {
        let rows = BLOCK.min(height - top);
        errors.clear();
        errors.resize(rows * width, 0);
        for channel in 0..u32::from(colors) {
            let length = reader.u32()?;
            if length >> 30 != 0 {
                return Err(broken("対応していない符号です"));
            }
            decode_golomb(reader.take(length.div_ceil(8))?, &mut errors, channel * 8)?;
        }
        let filters = &filters[block_row * columns..][..columns];
        for row in 0..rows {
            let line = &mut pixels[(top + row) * width..][..width];
            let (mut left, mut upper_left) = (initial, initial);
            for (column, &filter) in filters.iter().enumerate() {
                let start = column * BLOCK;
                let block_width = BLOCK.min(width - start);
                // 奇数番目のブロックは下から、偶数行は右から並んでいる。
                let block_line = if column % 2 == 1 { rows - 1 - row } else { row };
                let from = start * rows + block_line * block_width;
                let errors = &errors[from..from + block_width];
                for x in 0..block_width {
                    let error = errors[if (top + row) % 2 == 0 {
                        x
                    } else {
                        block_width - 1 - x
                    }];
                    let upper = previous[start + x];
                    left = add_error(
                        predicted(left, upper, upper_left, filter & 1 == 1),
                        restore_color(filter >> 1, error),
                    );
                    upper_left = upper;
                    line[start + x] = left;
                }
            }
            previous.copy_from_slice(line);
        }
    }
    Ok((Bitmap::from_pixels(width as i32, height as i32, pixels), colors))
}
