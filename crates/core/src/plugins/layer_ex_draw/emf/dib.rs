//! 記録の中の画像 (DIB)。

use krkrz_graphics::{Bitmap, bmp, load::load};

const FILE_HEADER: usize = 14;
const INFO_HEADER: usize = 40;
const MASKS: u32 = 3;
const JPEG: u32 = 4;
const PNG: u32 = 5;

/// 記録の中での、見出しと画素の位置と長さ。
#[derive(Clone, Copy)]
pub struct Place {
    pub info: (u32, u32),
    pub pixels: (u32, u32),
}

impl Place {
    /// 記録に画像がついているかどうか。
    pub fn is_empty(&self) -> bool {
        self.info.1 == 0
    }

    /// `keeps_alpha` でなければ不透明にする。
    pub fn read(&self, record: &[u8], keeps_alpha: bool) -> Option<Bitmap> {
        let part = |(start, length): (u32, u32)| {
            let start = start as usize;
            record.get(start..start.checked_add(length as usize)?)
        };
        decode(part(self.info)?, part(self.pixels)?, keeps_alpha)
    }
}

/// 上下が逆に並んだ画像かどうか。
pub fn is_bottom_up(info: &[u8]) -> bool {
    info.get(8..12)
        .and_then(|height| height.try_into().ok())
        .is_none_or(|height| i32::from_le_bytes(height) > 0)
}

pub fn decode(info: &[u8], pixels: &[u8], keeps_alpha: bool) -> Option<Bitmap> {
    let compression = info
        .get(16..20)
        .map_or(0, |value| u32::from_le_bytes(value.try_into().expect("4 バイト")));
    if matches!(compression, JPEG | PNG) {
        return load(pixels).ok().map(|picture| picture.bitmap);
    }
    let mut info = info.to_vec();
    if keeps_alpha && compression == MASKS {
        // 色の位置だけが書かれているので、残りを不透明度として読ませる。
        info.truncate(INFO_HEADER);
        info[16..20].fill(0);
    }
    let start = FILE_HEADER + info.len();
    let mut file = b"BM".to_vec();
    file.extend(((start + pixels.len()) as u32).to_le_bytes());
    file.extend([0; 4]);
    file.extend((start as u32).to_le_bytes());
    file.extend(info);
    file.extend(pixels);
    let (mut image, _) = bmp::decode(&file).ok()?;
    if !keeps_alpha {
        image
            .pixels_mut()
            .iter_mut()
            .for_each(|pixel| *pixel |= 0xff00_0000);
    }
    Some(image)
}
