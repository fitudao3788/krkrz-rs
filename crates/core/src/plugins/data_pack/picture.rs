//! データパックを、JPEG や PNG の画像として見られるまま埋め込む。

use flate2::Crc;

const JPEG_START: &[u8] = &[0xff, 0xd8];
const JPEG_END: &[u8] = &[0xff, 0xd9];
const JPEG_SCAN: u8 = 0xda;
const JPEG_DATA: &[u8] = &[0xff, 0xeb];
/// 1 つの区切りに入れる、置き換える前のバイト数。
const JPEG_BLOCK_SIZE: usize = 0x4000;

const PNG_START: &[u8] = b"\x89PNG\r\n\x1a\n";
const PNG_DATA: &[u8; 4] = b"tjSs";
const PNG_END: &[u8; 4] = b"IEND";

/// 画像ではないか、壊れているときは `None`。
pub fn embed(picture: &[u8], pack: &[u8]) -> Option<Vec<u8>> {
    if picture.starts_with(PNG_START) {
        embed_png(picture, pack)
    } else {
        embed_jpeg(picture, pack)
    }
}

/// 埋め込まれていないときは `None`。
pub fn extract(picture: &[u8]) -> Option<Vec<u8>> {
    if picture.starts_with(PNG_START) {
        let (start, size) = find_chunk(picture, PNG_DATA)?;
        return Some(picture.get(start + 8..start + 8 + size)?.to_vec());
    }
    extract_jpeg(picture)
}

fn embed_jpeg(picture: &[u8], pack: &[u8]) -> Option<Vec<u8>> {
    let mut output = picture
        .strip_suffix(JPEG_END)
        .filter(|body| body.starts_with(JPEG_START))?
        .to_vec();
    for block in pack.chunks(JPEG_BLOCK_SIZE) {
        // 0xff は目印と間違われないように、0 を続けて書く。
        let escaped: Vec<u8> = block
            .iter()
            .flat_map(|&byte| std::iter::once(byte).chain((byte == 0xff).then_some(0)))
            .collect();
        output.extend(JPEG_DATA);
        output.extend((escaped.len() as u16 + 2).to_be_bytes());
        output.extend(escaped);
    }
    output.extend(JPEG_END);
    Some(output)
}

fn extract_jpeg(picture: &[u8]) -> Option<Vec<u8>> {
    let mut rest = picture.strip_prefix(JPEG_START)?;
    // 画素の並びが始まるまでの区切りは、読み飛ばす。
    while let [0xff, kind, high, low, ..] = *rest
        && kind != JPEG_SCAN
    {
        rest = rest.get(2 + usize::from(u16::from_be_bytes([high, low]))..)?;
    }
    let start = rest.windows(2).position(|pair| pair == JPEG_DATA)?;
    rest = &rest[start..];
    let mut output = Vec::new();
    while let Some(block) = rest.strip_prefix(JPEG_DATA) {
        let size = u16::from_be_bytes(*block.first_chunk()?).into();
        let mut bytes = block.get(2..size)?.iter();
        while let Some(&byte) = bytes.next() {
            output.push(byte);
            if byte == 0xff {
                bytes.next();
            }
        }
        rest = &block[size..];
    }
    Some(output)
}

/// 区切りの位置と、中身の大きさ。
fn find_chunk(picture: &[u8], kind: &[u8; 4]) -> Option<(usize, usize)> {
    let mut start = PNG_START.len();
    loop {
        let size = u32::from_be_bytes(*picture.get(start..)?.first_chunk()?) as usize;
        if picture.get(start + 4..start + 8)? == kind {
            return Some((start, size));
        }
        start = start.checked_add(size)?.checked_add(12)?;
    }
}

fn embed_png(picture: &[u8], pack: &[u8]) -> Option<Vec<u8>> {
    let (end, _) = find_chunk(picture, PNG_DATA).or_else(|| find_chunk(picture, PNG_END))?;
    let mut output = picture[..end].to_vec();
    for (kind, content) in [(PNG_DATA, pack), (PNG_END, &[])] {
        let mut check = Crc::new();
        check.update(kind);
        check.update(content);
        output.extend((content.len() as u32).to_be_bytes());
        output.extend(kind);
        output.extend(content);
        output.extend(check.sum().to_be_bytes());
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use krkrz_graphics::{
        Bitmap,
        load::{JpegOptions, encode_jpeg, encode_png, load},
    };

    use super::*;

    #[test]
    fn keeps_the_picture_readable() {
        let bitmap = Bitmap::new(32, 16, 0xff33_6699);
        let pack: Vec<u8> = (0..40_000_u32).map(|index| (index * 7 % 256) as u8).collect();
        for picture in [
            encode_jpeg(&bitmap, &JpegOptions::default()).unwrap(),
            encode_png(&bitmap, false).unwrap(),
        ] {
            assert_eq!(extract(&picture), None);
            let embedded = embed(&picture, &pack).unwrap();
            assert!(extract(&embedded).unwrap() == pack);
            assert_eq!(
                load(&embedded).unwrap().bitmap.pixels(),
                load(&picture).unwrap().bitmap.pixels()
            );
        }
    }
}
