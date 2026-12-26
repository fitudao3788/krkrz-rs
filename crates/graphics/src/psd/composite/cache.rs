//! 合成の途中の結果を、変わっていない間だけ使い回す。

use std::collections::HashMap;

use super::Stats;
use crate::{Bitmap, psd::chunk::Chunk};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// 別に合成したフォルダー。
    Group,
    /// いちばん下から、あるレイヤーまで。
    Prefix,
    /// 重ねる前の、1 枚のレイヤー。
    Surface,
}

/// 結果を決めるもの。同じなら、同じ結果になる。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signature {
    pub values: Vec<i64>,
    pub contents: Vec<Chunk>,
}

#[derive(Clone)]
pub struct Entry {
    pub signature: Signature,
    pub place: (i32, i32),
    pub image: Bitmap,
    pub stats: Stats,
    used: u64,
}

impl Entry {
    pub fn new(signature: Signature, place: (i32, i32), image: Bitmap, stats: Stats) -> Self {
        Self {
            signature,
            place,
            image,
            stats,
            used: 0,
        }
    }

    fn size(&self) -> usize {
        size_of_val(self.image.pixels())
    }
}

pub struct Cache {
    entries: HashMap<(Kind, usize), Entry>,
    bytes: usize,
    limit: usize,
    clock: u64,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            limit: 512 << 20,
            clock: 0,
        }
    }
}

impl Cache {
    pub fn find(&mut self, kind: Kind, layer: usize, signature: &Signature) -> Option<&Entry> {
        let entry = self.entries.get_mut(&(kind, layer))?;
        if entry.signature != *signature {
            return None;
        }
        self.clock += 1;
        entry.used = self.clock;
        Some(entry)
    }

    pub fn keep(&mut self, kind: Kind, layer: usize, mut entry: Entry) {
        self.remove((kind, layer));
        if entry.size() > self.limit {
            return;
        }
        self.clock += 1;
        entry.used = self.clock;
        self.bytes += entry.size();
        self.entries.insert((kind, layer), entry);
        self.trim();
    }

    fn remove(&mut self, key: (Kind, usize)) {
        if let Some(entry) = self.entries.remove(&key) {
            self.bytes -= entry.size();
        }
    }

    /// 上限に収まるまで、使っていないものから捨てる。
    fn trim(&mut self) {
        while self.bytes > self.limit {
            let oldest = self.entries.iter().min_by_key(|(_, entry)| entry.used);
            let Some(key) = oldest.map(|(key, _)| *key) else {
                break;
            };
            self.remove(key);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub fn set_limit(&mut self, bytes: usize) {
        self.limit = bytes;
        self.trim();
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }
}
