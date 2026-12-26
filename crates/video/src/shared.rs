//! 映像と音声で共有する読み込み元。

use std::{
    io::{Read, Result, Seek, SeekFrom},
    sync::{Arc, Mutex, PoisonError},
};

use krkrz_audio::ReadSeek;

/// それぞれが自分の位置を持つ。
#[derive(Clone)]
pub struct SharedReader {
    source: Arc<Mutex<Box<dyn ReadSeek>>>,
    size: u64,
    position: u64,
}

impl SharedReader {
    pub fn new(mut source: Box<dyn ReadSeek>) -> Result<Self> {
        let size = source.seek(SeekFrom::End(0))?;
        Ok(Self {
            source: Arc::new(Mutex::new(source)),
            size,
            position: 0,
        })
    }

    #[cfg(windows)]
    pub fn size(&self) -> u64 {
        self.size
    }
}

impl Read for SharedReader {
    fn read(&mut self, output: &mut [u8]) -> Result<usize> {
        let mut source = self.source.lock().unwrap_or_else(PoisonError::into_inner);
        source.seek(SeekFrom::Start(self.position))?;
        let count = source.read(output)?;
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for SharedReader {
    fn seek(&mut self, target: SeekFrom) -> Result<u64> {
        let (base, distance) = match target {
            SeekFrom::Start(position) => (position, 0),
            SeekFrom::Current(distance) => (self.position, distance),
            SeekFrom::End(distance) => (self.size, distance),
        };
        self.position = base
            .checked_add_signed(distance)
            .ok_or(std::io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}
