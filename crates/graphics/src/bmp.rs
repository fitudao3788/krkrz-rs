//! BMP の読み書き。後ろにセーブデータが続くファイルも読める。

use std::io;

use crate::{Bitmap, Mask};

const FILE_HEADER: usize = 14;
const INFO_HEADER: usize = 40;
/// OS/2 で使われた、古い見出し。
const OLD_INFO_HEADER: usize = 12;
/// 8 ビットで保存するときの、赤・緑・青の段階の数。
const LEVELS: [u32; 3] = [6, 7, 6];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    Palette,
    Color,
    ColorAlpha,
}

impl Depth {
    fn bytes(self) -> usize {
        match self {
            Self::Palette => 1,
            Self::Color => 3,
            Self::ColorAlpha => 4,
        }
    }
}

fn broken(reason: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("BMP を読み込めません: {reason}"),
    )
}

pub fn is_bmp(bytes: &[u8]) -> bool {
    bytes.starts_with(b"BM")
}

/// 1 画素の中で、1 つの成分が占めるビット。
#[derive(Clone, Copy, Default)]
struct Field {
    shift: u32,
    max: u32,
}

impl Field {
    fn new(mask: u32) -> Self {
        let shift = mask.trailing_zeros() % 32;
        Self {
            shift,
            max: mask >> shift,
        }
    }

    /// 0 から 255 までの値に直す。
    fn value(self, pixel: u32) -> u8 {
        if self.max == 0 {
            0
        } else {
            (u64::from(pixel >> self.shift & self.max) * 255 / u64::from(self.max)) as u8
        }
    }
}

struct Header {
    width: i32,
    height: i32,
    is_top_down: bool,
    bits: usize,
    /// 連続する画素をまとめる圧縮。
    is_run_length: bool,
    palette: usize,
    /// パレットの 1 色のバイト数。
    palette_step: usize,
    pixels: usize,
    /// 青、緑、赤、不透明度。
    fields: [Field; 4],
}

impl Header {
    fn read(bytes: &[u8]) -> io::Result<Self> {
        let number = |at: usize| -> io::Result<u32> {
            let field = bytes
                .get(at..at + 4)
                .ok_or_else(|| broken("途中で終わっています"))?;
            Ok(u32::from_le_bytes(field.try_into().expect("4 バイト")))
        };
        let info_size = number(14)? as usize;
        let is_old = info_size == OLD_INFO_HEADER;
        if !is_old && info_size < INFO_HEADER {
            return Err(broken("対応していない形式です"));
        }
        let (width, height, bits, compression) = if is_old {
            let size = number(18)?;
            ((size & 0xffff) as i32, (size >> 16) as i32, number(22)? >> 16, 0)
        } else {
            (
                number(18)? as i32,
                number(22)? as i32,
                number(26)? >> 16,
                number(30)?,
            )
        };
        // 1 と 2 は連長圧縮、3 は成分のビットの指定。
        if !matches!(
            (compression, bits),
            (0, 1 | 4 | 8 | 16 | 24 | 32) | (1, 8) | (2, 4) | (3, 16 | 32)
        ) {
            return Err(broken(&format!(
                "対応していない形式です ({bits} ビット、圧縮 {compression})"
            )));
        }
        if width <= 0 || height == 0 || height == i32::MIN {
            return Err(broken("大きさが正しくありません"));
        }
        let masks = match (compression, bits) {
            (3, _) => {
                let alpha = if info_size >= INFO_HEADER + 16 {
                    number(66)?
                } else {
                    0
                };
                [number(62)?, number(58)?, number(54)?, alpha]
            }
            (_, 16) => [0x1f, 0x3e0, 0x7c00, 0],
            _ => [0xff, 0xff00, 0xff_0000, 0xff00_0000],
        };
        let masks_after_header = if compression == 3 && info_size == INFO_HEADER {
            12
        } else {
            0
        };
        Ok(Self {
            width,
            height: height.abs(),
            is_top_down: height < 0,
            bits: bits as usize,
            is_run_length: matches!(compression, 1 | 2),
            palette: FILE_HEADER + info_size + masks_after_header,
            palette_step: if is_old { 3 } else { 4 },
            pixels: number(10)? as usize,
            fields: masks.map(Field::new),
        })
    }

    fn line_length(&self) -> usize {
        (self.width as usize * self.bits).div_ceil(32) * 4
    }

    /// 上から順に並べた行。
    fn lines(&self, bytes: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        let length = self.line_length();
        let size = length
            .checked_mul(self.height as usize)
            .ok_or_else(|| broken("大きすぎます"))?;
        let body = bytes
            .get(self.pixels..)
            .ok_or_else(|| broken("途中で終わっています"))?;
        let mut lines: Vec<_> = if self.is_run_length {
            self.expand(body, vec![0; size])
                .chunks_exact(length)
                .map(<[u8]>::to_vec)
                .collect()
        } else {
            let body = body.get(..size).ok_or_else(|| broken("途中で終わっています"))?;
            body.chunks_exact(length).map(<[u8]>::to_vec).collect()
        };
        if !self.is_top_down {
            lines.reverse();
        }
        Ok(lines)
    }

    /// 連長圧縮を元に戻す。途中で終わっていれば、残りは 0 のまま。
    fn expand(&self, body: &[u8], mut output: Vec<u8>) -> Vec<u8> {
        let (width, length, bits) = (self.width as usize, self.line_length(), self.bits);
        let (mut x, mut y) = (0, 0);
        let mut put = |x: usize, y: usize, index: u8| {
            if x < width && y < output.len() / length {
                output[y * length + x * bits / 8] |= index << (8 - bits - x * bits % 8);
            }
        };
        // 4 ビットでは、1 バイトに 2 画素が入っている。
        let index = |bytes: &[u8], at: usize| match bits {
            8 => bytes[at],
            _ => bytes[at / 2] >> (4 - at % 2 * 4) & 0xf,
        };
        let mut rest = body;
        while let [count, value, after @ ..] = rest {
            rest = after;
            match (*count, *value) {
                (0, 0) => (x, y) = (0, y + 1),
                (0, 1) => break,
                (0, 2) => {
                    let [right, down, after @ ..] = rest else { break };
                    (x, y) = (x + usize::from(*right), y + usize::from(*down));
                    rest = after;
                }
                (0, count) => {
                    let count = usize::from(count);
                    let size = (count * bits).div_ceil(8);
                    let Some(literal) = rest.get(..size) else { break };
                    (0..count).for_each(|at| put(x + at, y, index(literal, at)));
                    x += count;
                    rest = rest.get(size.next_multiple_of(2)..).unwrap_or_default();
                }
                (count, value) => {
                    let count = usize::from(count);
                    (0..count)
                        .for_each(|at| put(x + at, y, index(&[value], if bits == 8 { 0 } else { at % 2 })));
                    x += count;
                }
            }
        }
        output
    }

    fn index(&self, line: &[u8], x: usize) -> u8 {
        let bit = x * self.bits;
        line[bit / 8] >> (8 - self.bits - bit % 8) & (0xff >> (8 - self.bits))
    }

    fn color(&self, pixel: u32) -> u32 {
        let [blue, green, red, alpha] = self.fields;
        let alpha = if alpha.max == 0 { 0xff } else { alpha.value(pixel) };
        u32::from_le_bytes([blue.value(pixel), green.value(pixel), red.value(pixel), alpha])
    }
}

/// 見出しから分かること。
pub struct Information {
    pub width: i32,
    pub height: i32,
    pub bits: usize,
    /// パレットの色の数。
    pub colors: usize,
}

pub fn information(bytes: &[u8]) -> io::Result<Information> {
    let Header {
        width, height, bits, ..
    } = Header::read(bytes)?;
    Ok(Information {
        width,
        height,
        bits,
        colors: if bits <= 8 { 1 << bits } else { 0 },
    })
}

/// 画像と、不透明度を持つかどうか。
pub fn decode(bytes: &[u8]) -> io::Result<(Bitmap, bool)> {
    let header = Header::read(bytes)?;
    let width = header.width as usize;
    let lines = header.lines(bytes)?;
    let color = |index: u8| {
        let at = header.palette + usize::from(index) * header.palette_step;
        bytes
            .get(at..at + 3)
            .map_or(0, |color| u32::from_le_bytes([color[0], color[1], color[2], 0]))
            | 0xff00_0000
    };
    let mut pixels = Vec::with_capacity(width * lines.len());
    for line in lines {
        match header.bits {
            32 => pixels.extend(
                line.as_chunks()
                    .0
                    .iter()
                    .map(|&pixel| header.color(u32::from_le_bytes(pixel))),
            ),
            24 => pixels.extend(
                line.as_chunks()
                    .0
                    .iter()
                    .take(width)
                    .map(|&[blue, green, red]| u32::from_le_bytes([blue, green, red, 0xff])),
            ),
            16 => {
                let words = line.as_chunks().0.iter().take(width);
                pixels.extend(words.map(|&pixel| header.color(u16::from_le_bytes(pixel).into())));
            }
            _ => pixels.extend((0..width).map(|x| color(header.index(&line, x)))),
        }
    }
    Ok((
        Bitmap::from_pixels(header.width, header.height, pixels),
        header.bits == 32 && header.fields[3].max != 0,
    ))
}

/// パレットの番号のまま読む。パレットを使わない画像なら `None`。
pub fn decode_indexes(bytes: &[u8]) -> io::Result<Option<Mask>> {
    let header = Header::read(bytes)?;
    if header.bits > 8 {
        return Ok(None);
    }
    let width = header.width as usize;
    let pixels = header
        .lines(bytes)?
        .into_iter()
        .flat_map(|line| (0..width).map(|x| header.index(&line, x)).collect::<Vec<_>>());
    Ok(Some(Mask::from_pixels(
        header.width,
        header.height,
        pixels.collect(),
    )))
}

fn palette_index(pixel: u32) -> u8 {
    let [blue, green, red, _] = pixel.to_le_bytes().map(u32::from);
    let level = |value: u32, levels: u32| (value * (levels - 1) + 127) / 255;
    (level(red, LEVELS[0]) * LEVELS[1] * LEVELS[2]
        + level(green, LEVELS[1]) * LEVELS[2]
        + level(blue, LEVELS[2])) as u8
}

fn palette() -> impl Iterator<Item = u32> {
    let [reds, greens, blues] = LEVELS;
    let colors = (0..reds * greens * blues).map(move |index| {
        let red = index / (greens * blues) * 255 / (reds - 1);
        let green = index / blues % greens * 255 / (greens - 1);
        let blue = index % blues * 255 / (blues - 1);
        red << 16 | green << 8 | blue
    });
    colors.chain(std::iter::repeat(0)).take(256)
}

pub fn encode(image: &Bitmap, depth: Depth) -> Vec<u8> {
    let line = (image.width() as usize * depth.bytes()).next_multiple_of(4);
    let header = FILE_HEADER + INFO_HEADER + if depth == Depth::Palette { 1024 } else { 0 };
    let size = header + line * image.height() as usize;
    let mut bytes = Vec::with_capacity(size);
    bytes.extend(b"BM");
    for value in [
        size as u32,
        0,
        header as u32,
        INFO_HEADER as u32,
        image.width() as u32,
        image.height() as u32,
    ] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(1u16.to_le_bytes());
    bytes.extend((depth.bytes() as u16 * 8).to_le_bytes());
    bytes.extend([0; 24]);
    if depth == Depth::Palette {
        bytes.extend(palette().flat_map(u32::to_le_bytes));
    }
    for y in (0..image.height()).rev() {
        let start = bytes.len();
        match depth {
            Depth::Palette => bytes.extend(image.row(y).iter().map(|&pixel| palette_index(pixel))),
            _ => bytes.extend(
                image
                    .row(y)
                    .iter()
                    .flat_map(|pixel| pixel.to_le_bytes().into_iter().take(depth.bytes())),
            ),
        }
        bytes.resize(start + line, 0);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Bitmap {
        Bitmap::from_pixels(
            3,
            2,
            vec![
                0xffff_0000,
                0xff00_ff00,
                0xff00_00ff,
                0xff00_0000,
                0xffff_ffff,
                0xffff_ff00,
            ],
        )
    }

    #[test]
    fn round_trips_every_depth() {
        for (depth, size) in [
            (Depth::Palette, 1078 + 8),
            (Depth::Color, 54 + 24),
            (Depth::ColorAlpha, 54 + 24),
        ] {
            let mut bytes = encode(&sample(), depth);
            assert_eq!(bytes.len(), size, "{depth:?}");
            bytes.extend(b"save data");
            let (image, has_alpha) = decode(&bytes).unwrap();
            assert_eq!(image.pixels(), sample().pixels(), "{depth:?}");
            assert_eq!(has_alpha, depth == Depth::ColorAlpha);
        }
    }

    #[test]
    fn rejects_truncated_files() {
        let bytes = encode(&sample(), Depth::Color);
        for length in [2, 20, 53, bytes.len() - 1] {
            assert!(decode(&bytes[..length]).is_err(), "{length}");
        }
    }

    #[test]
    fn keeps_palette_indexes() {
        let indexes = decode_indexes(&encode(&sample(), Depth::Palette))
            .unwrap()
            .unwrap();
        assert_eq!(indexes.pixels(), [210, 36, 5, 0, 251, 246]);
        assert!(
            decode_indexes(&encode(&sample(), Depth::Color))
                .unwrap()
                .is_none()
        );
    }

    /// 見出しと画素を組み合わせたファイル。
    fn file(size: (i32, i32), bits: u16, compression: u32, extra: &[u8], pixels: &[u8]) -> Vec<u8> {
        let start = (FILE_HEADER + INFO_HEADER + extra.len()) as u32;
        let mut bytes = b"BM".to_vec();
        [0, 0, start, INFO_HEADER as u32, size.0 as u32, size.1 as u32]
            .iter()
            .for_each(|value| bytes.extend(value.to_le_bytes()));
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(bits.to_le_bytes());
        bytes.extend(compression.to_le_bytes());
        bytes.extend([0; 20]);
        bytes.extend(extra);
        bytes.extend(pixels);
        bytes
    }

    #[test]
    fn reads_16_bits() {
        let (image, _) = decode(&file((2, 1), 16, 0, &[], &[0x00, 0x7c, 0x1f, 0x00])).unwrap();
        assert_eq!(image.pixels(), [0xffff_0000, 0xff00_00ff]);
        let masks: Vec<u8> = [0xf800u32, 0x07e0, 0x001f]
            .iter()
            .flat_map(|mask| mask.to_le_bytes())
            .collect();
        let (image, _) = decode(&file((2, 1), 16, 3, &masks, &[0x00, 0xf8, 0xe0, 0x07])).unwrap();
        assert_eq!(image.pixels(), [0xffff_0000, 0xff00_ff00]);
    }

    #[test]
    fn expands_runs() {
        let indexes = |bits, compression, pixels: &[u8]| {
            decode_indexes(&file((5, 2), bits, compression, &[0; 1024], pixels))
                .unwrap()
                .unwrap()
                .pixels()
                .to_vec()
        };
        assert_eq!(
            indexes(8, 1, &[2, 7, 0, 3, 1, 2, 3, 0, 0, 0, 0, 2, 1, 0, 1, 9, 0, 1]),
            [0, 9, 0, 0, 0, 7, 7, 1, 2, 3]
        );
        assert_eq!(
            indexes(4, 2, &[3, 0x12, 0, 0, 5, 0x34, 0, 1]),
            [3, 4, 3, 4, 3, 1, 2, 1, 0, 0]
        );
    }
}
