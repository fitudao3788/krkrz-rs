//! ファイルを、読んだ分だけ展開して復号する。

use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    sync::Arc,
};

use flate2::bufread::ZlibDecoder;

use crate::{Decryptor, Entry, Segment, positioned::read_at};

/// ファイル全体をメモリに載せずに、読んだ分だけ展開と復号をする。
pub struct EntryReader {
    file: Arc<File>,
    segments: Vec<Segment>,
    size: u64,
    position: u64,
    inflating: Option<Inflating>,
    decryptor: Option<Box<dyn Decryptor>>,
}

/// 展開中の圧縮された区間。
struct Inflating {
    segment: usize,
    /// 次に出てくるバイトの、ファイル内での位置。
    position: u64,
    decoder: ZlibDecoder<BufReader<StoredRange>>,
}

/// アーカイブの一部分。
struct StoredRange {
    file: Arc<File>,
    offset: u64,
    remaining: u64,
}

impl Read for StoredRange {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let limit = clamp(buffer.len(), self.remaining);
        let count = read_at(&self.file, &mut buffer[..limit], self.offset)?;
        self.offset += count as u64;
        self.remaining -= count as u64;
        Ok(count)
    }
}

impl EntryReader {
    pub(crate) fn new(file: Arc<File>, entry: &Entry, decryptor: Option<Box<dyn Decryptor>>) -> Self {
        Self {
            file,
            segments: entry.segments.clone(),
            size: entry.size,
            position: 0,
            inflating: None,
            decryptor,
        }
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    fn read_compressed(&mut self, index: usize, buffer: &mut [u8]) -> io::Result<usize> {
        // zlib は途中から展開できないため、戻るときは区間の先頭からやり直す。
        let mut inflating = match self.inflating.take() {
            Some(current) if current.segment == index && current.position <= self.position => current,
            _ => self.start_inflating(index),
        };
        let skipped = self.position - inflating.position;
        if io::copy(&mut (&mut inflating.decoder).take(skipped), &mut io::sink())? != skipped {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let count = inflating.decoder.read(buffer)?;
        inflating.position = self.position + count as u64;
        self.inflating = Some(inflating);
        Ok(count)
    }

    fn start_inflating(&self, index: usize) -> Inflating {
        let segment = &self.segments[index];
        let stored = StoredRange {
            file: self.file.clone(),
            offset: segment.archive_offset,
            remaining: segment.stored_size,
        };
        Inflating {
            segment: index,
            position: segment.file_offset,
            decoder: ZlibDecoder::new(BufReader::with_capacity(32 * 1024, stored)),
        }
    }
}

impl Read for EntryReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() || self.position >= self.size {
            return Ok(0);
        }
        let index = self
            .segments
            .partition_point(|segment| segment.file_offset + segment.size <= self.position);
        let segment = &self.segments[index];
        let inside = self.position - segment.file_offset;
        let limit = clamp(buffer.len(), segment.size - inside);
        let buffer = &mut buffer[..limit];
        let count = if segment.compressed {
            self.read_compressed(index, buffer)?
        } else {
            read_at(&self.file, buffer, segment.archive_offset + inside)?
        };
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if let Some(decryptor) = &self.decryptor {
            decryptor.decrypt(self.position, &mut buffer[..count]);
        }
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for EntryReader {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let position = match target {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.size.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

fn clamp(length: usize, remaining: u64) -> usize {
    usize::try_from(remaining).map_or(length, |remaining| remaining.min(length))
}
