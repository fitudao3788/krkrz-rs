//! ファイルの一部。元のファイルを共有する。

use std::{
    fmt,
    ops::{Deref, Range},
    sync::Arc,
};

#[derive(Clone, Default)]
pub struct Chunk {
    source: Arc<Vec<u8>>,
    place: Range<usize>,
}

impl Chunk {
    pub fn new(source: &Arc<Vec<u8>>, place: Range<usize>) -> Self {
        Self {
            source: Arc::clone(source),
            place,
        }
    }

    /// 元のファイルでの場所。
    pub fn start(&self) -> usize {
        self.place.start
    }
}

impl From<Vec<u8>> for Chunk {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            place: 0..bytes.len(),
            source: Arc::new(bytes),
        }
    }
}

impl Deref for Chunk {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.source[self.place.clone()]
    }
}

impl fmt::Debug for Chunk {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{:?}", self.place)
    }
}

/// 中身は比べず、同じ場所を指すかどうかだけを見る。
impl PartialEq for Chunk {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source) && self.place == other.place
    }
}
