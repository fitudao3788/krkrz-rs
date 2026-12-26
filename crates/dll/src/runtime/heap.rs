//! DLL が使うメモリーの割り当て。

use std::collections::HashMap;

use crate::machine::memory::Memory;

/// 各ブロックの前に置く、大きさを書く場所。ブロックの先頭を 16 の倍数にそろえる。
const HEADER: u32 = 16;
const PAGE: u32 = 0x1000;
/// これより多くは割り当てない。
const LIMIT: u32 = 0x4000_0000;

#[derive(Default)]
pub struct Heap {
    /// 大きさごとの、空いているブロック。
    free: HashMap<u32, Vec<u32>>,
    next: u32,
    end: u32,
}

/// 使い回しやすいように、大きさの種類を減らす。
fn round(size: u32) -> Option<u32> {
    if size <= 0x1000 {
        return Some(size.max(1).next_multiple_of(16));
    }
    size.checked_next_multiple_of(1 << (size.ilog2() - 2))
        .filter(|size| *size < LIMIT)
}

impl Heap {
    /// 中身は 0 とは限らない。足りなければ `None`。
    pub fn allocate(&mut self, memory: &mut Memory, size: u32) -> Option<u32> {
        let size = round(size)?;
        if let Some(address) = self.free.get_mut(&size).and_then(Vec::pop) {
            return Some(address);
        }
        let whole = size + HEADER;
        if self.end - self.next < whole {
            const CHUNK: u32 = 0x10_0000;
            let added = whole.max(CHUNK).next_multiple_of(PAGE);
            if memory.end().checked_add(added)? > LIMIT {
                return None;
            }
            self.next = memory.grow(added);
            self.end = self.next + added;
        }
        let address = self.next + HEADER;
        self.next += whole;
        memory.set_long(address - HEADER, size);
        Some(address)
    }

    pub fn size(memory: &Memory, address: u32) -> u32 {
        memory.long(address.wrapping_sub(HEADER))
    }

    pub fn release(&mut self, memory: &Memory, address: u32) {
        if address != 0 {
            let size = Self::size(memory, address);
            self.free.entry(size).or_default().push(address);
        }
    }

    /// 先頭がページの境目にある、0 で埋まったメモリー。
    pub fn pages(memory: &mut Memory, size: u32) -> Option<u32> {
        let size = size.checked_next_multiple_of(PAGE)?;
        if memory.end().checked_add(size)? > LIMIT {
            return None;
        }
        Some(memory.grow(size))
    }
}
