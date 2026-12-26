//! フォントファイルから、名前や太さなどの表だけを抜き出す。

use std::io::{Read, Seek, SeekFrom};

/// フォントを探すのに要る表。並びは、名前の順でなければならない。
const TABLES: [&[u8; 4]; 6] = [b"OS/2", b"head", b"hhea", b"maxp", b"name", b"post"];
const HEADER_BYTES: usize = 12;
const RECORD_BYTES: usize = 16;
/// これより大きな表は、壊れたファイルとみなす。
const LARGEST_TABLE: usize = 16 << 20;

/// 字形を除いた、小さなフォントを作る。複数の書体を持つファイルなど、対応しない形なら `None`。
pub fn summarize(font: &mut (impl Read + Seek + ?Sized)) -> Option<Vec<u8>> {
    let mut header = [0; HEADER_BYTES];
    font.read_exact(&mut header).ok()?;
    if !matches!(&header[..4], [0, 1, 0, 0] | b"OTTO" | b"true") {
        return None;
    }
    let count = usize::from(u16::from_be_bytes([header[4], header[5]]));
    let mut records = vec![0; count * RECORD_BYTES];
    font.read_exact(&mut records).ok()?;
    let mut found: Vec<_> = records
        .as_chunks::<RECORD_BYTES>()
        .0
        .iter()
        .filter(|record| TABLES.iter().any(|tag| record[..4] == **tag))
        .collect();
    found.sort();
    let mut summary = header.to_vec();
    summary[4..6].copy_from_slice(&(found.len() as u16).to_be_bytes());
    summary.resize(HEADER_BYTES + found.len() * RECORD_BYTES, 0);
    for (index, record) in found.into_iter().enumerate() {
        let number =
            |at: usize| u32::from_be_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]]);
        let (offset, length) = (number(8), number(12));
        let start = summary.len();
        if length as usize > LARGEST_TABLE {
            return None;
        }
        font.seek(SeekFrom::Start(offset.into())).ok()?;
        summary.resize(start + length as usize, 0);
        font.read_exact(&mut summary[start..]).ok()?;
        let at = HEADER_BYTES + index * RECORD_BYTES;
        summary[at..at + RECORD_BYTES].copy_from_slice(record);
        summary[at + 8..at + 12].copy_from_slice(&(start as u32).to_be_bytes());
        summary.resize(summary.len().next_multiple_of(4), 0);
    }
    Some(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_small_tables() {
        let tables: [(&[u8; 4], &[u8]); 3] =
            [(b"glyf", &[9; 100]), (b"name", b"names"), (b"head", b"heads!")];
        let mut font = vec![0, 1, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0];
        let mut offset = 12 + 16 * 3;
        for (tag, bytes) in tables {
            font.extend(
                [
                    &tag[..],
                    &[0; 4],
                    &(offset as u32).to_be_bytes(),
                    &(bytes.len() as u32).to_be_bytes(),
                ]
                .concat(),
            );
            offset += bytes.len();
        }
        tables.iter().for_each(|(_, bytes)| font.extend(*bytes));
        let summary = summarize(&mut std::io::Cursor::new(font)).unwrap();
        let expected = [
            &[0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0][..],
            b"head\0\0\0\0\0\0\0\x2c\0\0\0\x06name\0\0\0\0\0\0\0\x34\0\0\0\x05heads!\0\0names\0\0\0",
        ];
        assert_eq!(summary, expected.concat());
        assert!(summarize(&mut std::io::Cursor::new(b"ttcf........".to_vec())).is_none());
    }
}
