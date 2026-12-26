//! XP3 の索引の読み取り。

use std::{
    fs::File,
    io::{self, Read},
};

use crate::positioned::read_exact_at;

const MAGIC: &[u8; 11] = b"XP3\r\n \n\x1a\x8b\x67\x01";
const INDEX_COMPRESSED: u8 = 0x01;
const INDEX_CONTINUES: u8 = 0x80;
const SEGMENT_COMPRESSED: u32 = 0x07;
const ENTRY_PROTECTED: u32 = 0x8000_0000;
/// 壊れた索引で大量のメモリを確保しないための上限。
const MAX_INDEX_SIZE: u64 = 1 << 30;

#[derive(Debug, Clone)]
pub struct Segment {
    pub compressed: bool,
    /// アーカイブ内の位置。
    pub archive_offset: u64,
    /// 展開後のファイル内での位置。
    pub file_offset: u64,
    pub size: u64,
    pub stored_size: u64,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub protected: bool,
    pub size: u64,
    pub hash: u32,
    pub segments: Vec<Segment>,
}

/// アーカイブの始まる位置。実行ファイルの後ろに結合されていることもある。
fn find_start(file: &File) -> io::Result<u64> {
    const BLOCK: usize = 256 << 10;
    const ALIGNMENT: usize = 16;
    let mut head = [0; MAGIC.len()];
    read_exact_at(file, &mut head, 0)?;
    if head == *MAGIC {
        return Ok(0);
    }
    if !head.starts_with(b"MZ") {
        return Err(invalid("XP3 ではありません"));
    }
    let size = file.metadata()?.len();
    let mut block = vec![0; BLOCK];
    for offset in (0..size).step_by(BLOCK) {
        let length = (size - offset).min(BLOCK as u64) as usize;
        read_exact_at(file, &mut block[..length], offset)?;
        if let Some(found) = block[..length]
            .chunks(ALIGNMENT)
            .position(|chunk| chunk.starts_with(MAGIC))
        {
            return Ok(offset + (found * ALIGNMENT) as u64);
        }
    }
    Err(invalid("実行ファイルに XP3 が結合されていません"))
}

pub fn read_index(file: &File) -> io::Result<Vec<Entry>> {
    let archive_size = file.metadata()?.len();
    let start = find_start(file)?;
    let mut header = [0; 8];
    read_exact_at(file, &mut header, start + MAGIC.len() as u64)?;
    let absolute = |offset: u64| {
        start
            .checked_add(offset)
            .ok_or_else(|| invalid("索引の位置が不正です"))
    };
    let mut offset = absolute(u64::from_le_bytes(header))?;
    let mut entries = Vec::new();
    loop {
        let mut flag = [0];
        read_exact_at(file, &mut flag, offset)?;
        let (index, end) = read_index_block(file, archive_size, offset + 1, flag[0])?;
        parse_entries(&index, start, &mut entries)?;
        if flag[0] & INDEX_CONTINUES == 0 {
            return Ok(entries);
        }
        let mut next = [0; 8];
        read_exact_at(file, &mut next, end)?;
        let next = absolute(u64::from_le_bytes(next))?;
        if next <= offset {
            return Err(invalid("索引の続きの位置が不正です"));
        }
        offset = next;
    }
}

/// 索引の内容と、その直後の位置を返す。
fn read_index_block(file: &File, archive_size: u64, offset: u64, flag: u8) -> io::Result<(Vec<u8>, u64)> {
    let compressed = flag & INDEX_COMPRESSED != 0;
    let mut sizes = [0; 16];
    let sizes = &mut sizes[..if compressed { 16 } else { 8 }];
    read_exact_at(file, sizes, offset)?;
    let mut fields = Fields(sizes);
    let stored_size = fields.u64()?;
    let size = if compressed { fields.u64()? } else { stored_size };
    if stored_size > archive_size || size > MAX_INDEX_SIZE {
        return Err(invalid("索引の大きさが不正です"));
    }
    let start = offset + sizes.len() as u64;
    let mut stored = vec![0; stored_size as usize];
    read_exact_at(file, &mut stored, start)?;
    let end = start + stored_size;
    if !compressed {
        return Ok((stored, end));
    }
    let mut index = Vec::with_capacity(size as usize);
    flate2::read::ZlibDecoder::new(&stored[..])
        .take(size + 1)
        .read_to_end(&mut index)?;
    if index.len() as u64 != size {
        return Err(invalid("索引の大きさが一致しません"));
    }
    Ok((index, end))
}

fn parse_entries(index: &[u8], start: u64, entries: &mut Vec<Entry>) -> io::Result<()> {
    let mut chunks = Fields(index);
    while let Some((tag, body)) = chunks.chunk()? {
        if tag == *b"File" {
            entries.push(parse_entry(body, start)?);
        }
    }
    Ok(())
}

fn parse_entry(body: &[u8], start: u64) -> io::Result<Entry> {
    let mut entry = Entry {
        name: String::new(),
        protected: false,
        size: 0,
        hash: 0,
        segments: Vec::new(),
    };
    let mut chunks = Fields(body);
    while let Some((tag, body)) = chunks.chunk()? {
        let mut fields = Fields(body);
        match &tag {
            b"info" => {
                entry.protected = fields.u32()? & ENTRY_PROTECTED != 0;
                fields.take(16)?; // 展開後と格納時の大きさ
                let length = fields.u16()? as usize;
                let units: Vec<u16> = fields
                    .take(length * 2)?
                    .as_chunks()
                    .0
                    .iter()
                    .map(|&unit| u16::from_le_bytes(unit))
                    .collect();
                entry.name = String::from_utf16_lossy(&units);
            }
            b"segm" => entry.segments = parse_segments(body, start)?,
            b"adlr" => entry.hash = fields.u32()?,
            _ => {}
        }
    }
    // 警告文だけのダミー項目は、記録された大きさが実際と違う。
    entry.size = entry
        .segments
        .last()
        .map_or(0, |last| last.file_offset + last.size);
    Ok(entry)
}

fn parse_segments(body: &[u8], start: u64) -> io::Result<Vec<Segment>> {
    let mut fields = Fields(body);
    let mut file_offset = 0u64;
    let mut segments = Vec::with_capacity(body.len() / 28);
    while !fields.0.is_empty() {
        let compressed = fields.u32()? & SEGMENT_COMPRESSED != 0;
        let (archive_offset, size, stored_size) = (fields.u64()?, fields.u64()?, fields.u64()?);
        if !compressed && size != stored_size {
            return Err(invalid("無圧縮の区間の大きさが一致しません"));
        }
        let end = file_offset
            .checked_add(size)
            .ok_or_else(|| invalid("区間が大きすぎます"))?;
        let archive_offset = archive_offset
            .checked_add(start)
            .filter(|offset| offset.checked_add(stored_size).is_some())
            .ok_or_else(|| invalid("区間の位置が不正です"))?;
        segments.push(Segment {
            compressed,
            archive_offset,
            file_offset,
            size,
            stored_size,
        });
        file_offset = end;
    }
    Ok(segments)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// リトルエンディアンの値を先頭から順に取り出す。
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        let (head, rest) = self
            .0
            .split_at_checked(count)
            .ok_or_else(|| invalid("索引が途中で切れています"))?;
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        Ok(self.take(N)?.try_into().unwrap())
    }

    fn u16(&mut self) -> io::Result<u16> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> io::Result<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> io::Result<u64> {
        self.array().map(u64::from_le_bytes)
    }

    fn chunk(&mut self) -> io::Result<Option<([u8; 4], &'a [u8])>> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let tag = self.array()?;
        let size = usize::try_from(self.u64()?).map_err(|_| invalid("索引の項目が大きすぎます"))?;
        Ok(Some((tag, self.take(size)?)))
    }
}
