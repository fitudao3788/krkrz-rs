//! スクリプトなどのテキストの読み書き。

use std::{
    cell::Cell,
    io::{self, Read},
};

use flate2::read::ZlibDecoder;

const UTF16_MARK: [u8; 2] = [0xff, 0xfe];
const UTF8_MARK: [u8; 3] = [0xef, 0xbb, 0xbf];
const SCRAMBLED_MARK: [u8; 2] = [0xfe, 0xfe];
const MAX_TEXT_SIZE: u64 = 1 << 30;

fn units(bytes: &[u8]) -> impl Iterator<Item = u16> {
    bytes.as_chunks().0.iter().map(|&unit| u16::from_le_bytes(unit))
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "テキストの形式が不正です")
}

thread_local! {
    static IS_UTF8: Cell<bool> = const { Cell::new(false) };
}

/// 印のないテキストの文字コード。Shift_JIS のときも、UTF-8 として正しければ UTF-8 として読む。
pub fn default_encoding() -> &'static str {
    if IS_UTF8.get() { "UTF-8" } else { "Shift_JIS" }
}

pub fn set_default_encoding(name: &str) -> io::Result<()> {
    IS_UTF8.set(match name {
        "UTF-8" => true,
        "Shift_JIS" => false,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("文字コード {name} には対応していません"),
            ));
        }
    });
    Ok(())
}

pub fn decode_shift_jis(bytes: &[u8]) -> Vec<u16> {
    let (text, _) = encoding_rs::SHIFT_JIS.decode_without_bom_handling(bytes);
    text.encode_utf16().collect()
}

/// 表せない文字は `?` にする。
pub fn encode_shift_jis(units: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(units.len());
    for character in char::decode_utf16(units.iter().copied()) {
        let character = character.unwrap_or('?');
        let mut buffer = [0; 4];
        match encoding_rs::SHIFT_JIS.encode(character.encode_utf8(&mut buffer)) {
            (encoded, _, false) => bytes.extend_from_slice(&encoded),
            _ => bytes.push(b'?'),
        }
    }
    bytes
}

/// 文字コードと簡易な暗号を判別して、UTF-16 にする。
pub fn decode(bytes: &[u8]) -> io::Result<Vec<u16>> {
    if let Some(body) = bytes.strip_prefix(&UTF16_MARK) {
        return Ok(units(body).collect());
    }
    if let Some(body) = bytes.strip_prefix(&UTF8_MARK) {
        return Ok(String::from_utf8_lossy(body).encode_utf16().collect());
    }
    if let Some(body) = bytes.strip_prefix(&SCRAMBLED_MARK) {
        return unscramble(body);
    }
    Ok(match std::str::from_utf8(bytes) {
        Ok(text) => text.encode_utf16().collect(),
        Err(_) if IS_UTF8.get() => String::from_utf8_lossy(bytes).encode_utf16().collect(),
        Err(_) => decode_shift_jis(bytes),
    })
}

fn unscramble(body: &[u8]) -> io::Result<Vec<u16>> {
    let (&mode, body) = body.split_first().ok_or_else(invalid)?;
    let body = body.strip_prefix(&UTF16_MARK).ok_or_else(invalid)?;
    match mode {
        0 => Ok(units(body)
            .map(|unit| {
                if unit >= 0x20 {
                    unit ^ ((unit & 0xfe) << 8 ^ 1)
                } else {
                    unit
                }
            })
            .collect()),
        1 => Ok(units(body)
            .map(|unit| (unit & 0xaaaa) >> 1 | (unit & 0x5555) << 1)
            .collect()),
        2 => {
            let (sizes, stored) = body.split_at_checked(16).ok_or_else(invalid)?;
            let size = u64::from_le_bytes(sizes[8..].try_into().map_err(|_| invalid())?);
            if size > MAX_TEXT_SIZE {
                return Err(invalid());
            }
            let mut text = Vec::with_capacity(size as usize);
            ZlibDecoder::new(stored).take(size).read_to_end(&mut text)?;
            Ok(units(&text).collect())
        }
        _ => Err(invalid()),
    }
}

/// `mode` の `o` に続く数。ファイルの中で、文字列の始まる位置を表す。
pub fn offset(mode: &str) -> u64 {
    let digits = mode.split_once('o').map_or("", |(_, rest)| rest);
    let end = digits
        .find(|letter: char| !letter.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse().unwrap_or(0)
}

/// `mode` の `z` に続く 1 桁の数。圧縮の強さを表す。
fn compression(mode: &str) -> flate2::Compression {
    mode.split_once('z')
        .and_then(|(_, rest)| rest.chars().next()?.to_digit(10))
        .map_or_else(flate2::Compression::default, flate2::Compression::new)
}

/// 保存用に UTF-16 のバイト列にする。`mode` の `c` と `z` は原作と同じ簡易な変換。
pub fn encode(text: &[u16], mode: &str) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len() * 2 + 5);
    if mode.contains('z') {
        let body: Vec<u8> = text.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        let mut stored = Vec::new();
        flate2::read::ZlibEncoder::new(&body[..], compression(mode)).read_to_end(&mut stored)?;
        bytes.extend(SCRAMBLED_MARK);
        bytes.push(2);
        bytes.extend(UTF16_MARK);
        bytes.extend((stored.len() as u64).to_le_bytes());
        bytes.extend((body.len() as u64).to_le_bytes());
        bytes.extend(stored);
    } else if mode.contains('c') {
        bytes.extend(SCRAMBLED_MARK);
        bytes.push(1);
        bytes.extend(UTF16_MARK);
        bytes.extend(
            text.iter()
                .flat_map(|unit| ((unit & 0xaaaa) >> 1 | (unit & 0x5555) << 1).to_le_bytes()),
        );
    } else {
        bytes.extend(UTF16_MARK);
        bytes.extend(text.iter().flat_map(|unit| unit.to_le_bytes()));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_offset_in_mode() {
        assert_eq!(
            ["", "z", "o1078", "co54", "o12z"].map(offset),
            [0, 0, 1078, 54, 12]
        );
    }

    #[test]
    fn finds_compression_in_mode() {
        assert_eq!(
            ["z", "z0", "z9", "zo1078"].map(|mode| compression(mode).level()),
            [6, 0, 9, 6]
        );
    }

    #[test]
    fn round_trips_every_mode() {
        let text: Vec<u16> = "吉里吉里 abc\r\n".encode_utf16().collect();
        for mode in ["", "c", "z", "z0", "z9"] {
            assert_eq!(decode(&encode(&text, mode).unwrap()).unwrap(), text, "{mode}");
        }
    }
}
