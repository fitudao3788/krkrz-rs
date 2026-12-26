//! あらかじめ描かれた字形を集めた `.tft` ファイル。

use std::io;

use krkrz_graphics::Mask;

use super::Glyph;

const ITEM_SIZE: usize = 20;

pub struct PrerenderedFont {
    bytes: Vec<u8>,
    version: u8,
    count: usize,
    codes: usize,
    items: usize,
}

impl PrerenderedFont {
    pub fn new(bytes: Vec<u8>) -> io::Result<Self> {
        let broken = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "レンダリング済みフォントを読み込めません",
            )
        };
        let is_known = bytes.starts_with(b"TVP pre-rendered font\x1a") && bytes.get(23) == Some(&2);
        let version = *bytes
            .get(22)
            .filter(|&&version| is_known && version <= 1)
            .ok_or_else(broken)?;
        let mut font = Self {
            bytes,
            version,
            count: 0,
            codes: 0,
            items: 0,
        };
        let field = |offset| font.u32(offset).ok_or_else(broken);
        let (count, codes, items) = (field(24)?, field(28)?, field(32)?);
        if font.bytes.len() < (codes + count * 2).max(items + count * ITEM_SIZE) {
            return Err(broken());
        }
        (font.count, font.codes, font.items) = (count, codes, items);
        Ok(font)
    }

    fn u32(&self, offset: usize) -> Option<usize> {
        Some(u32::from_le_bytes(self.bytes.get(offset..offset + 4)?.try_into().ok()?) as usize)
    }

    fn i16(&self, offset: usize) -> i32 {
        i32::from(i16::from_le_bytes([self.bytes[offset], self.bytes[offset + 1]]))
    }

    /// 字形の情報の位置。文字コードは小さい順に並んでいる。
    fn find(&self, code: u16) -> Option<usize> {
        let (mut start, mut end) = (0, self.count);
        while start < end {
            let middle = (start + end) / 2;
            match (self.i16(self.codes + middle * 2) as u16).cmp(&code) {
                std::cmp::Ordering::Equal => return Some(self.items + middle * ITEM_SIZE),
                std::cmp::Ordering::Less => start = middle + 1,
                std::cmp::Ordering::Greater => end = middle,
            }
        }
        None
    }

    pub fn width(&self, code: u16) -> Option<i32> {
        self.find(code).map(|item| self.i16(item + 16))
    }

    pub fn glyph(&self, code: u16) -> Option<Glyph> {
        let item = self.find(code)?;
        let field = |index: usize| self.i16(item + 4 + index * 2);
        let (width, height) = (field(0), field(1));
        let count = (width * height) as usize;
        let mut pixels: Vec<u8> = Vec::with_capacity(count);
        let mut bytes = self.bytes.get(self.u32(item)?..)?.iter().copied();
        while pixels.len() < count {
            let byte = bytes.next()?;
            let run = match byte {
                0x41 if self.version == 0 => bytes.next()?,
                0x41.. if self.version != 0 => byte - 0x40,
                level => {
                    pixels.push((u32::from(level.min(64)) * 255 / 64) as u8);
                    continue;
                }
            };
            let last = pixels.last().copied().unwrap_or(0);
            pixels.resize(pixels.len() + usize::from(run), last);
        }
        pixels.truncate(count);
        Some(Glyph {
            shape: Mask::from_pixels(width, height, pixels),
            left: field(2),
            top: -field(3),
            advance: (field(4), field(5)),
        })
    }
}
