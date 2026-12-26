//! DLL から見えるメモリー。アドレスは、そのまま配列の番号になる。

use std::cell::Cell;

/// ここより下は使わない。`null` を通した読み書きを見つけるため。
pub const START: u32 = 0x1_0000;

#[derive(Default)]
pub struct Memory {
    bytes: Vec<u8>,
    /// 範囲の外を読み書きした、最初のアドレス。
    fault: Cell<Option<u32>>,
}

impl Memory {
    pub fn end(&self) -> u32 {
        self.bytes.len() as u32
    }

    /// 終わりに `size` バイトを加え、その先頭のアドレスを返す。
    pub fn grow(&mut self, size: u32) -> u32 {
        let start = self.end().max(START);
        self.bytes.resize(start as usize + size as usize, 0);
        start
    }

    pub fn has_fault(&self) -> bool {
        self.fault.get().is_some()
    }

    /// 全体の先頭と大きさ。
    pub fn raw(&mut self) -> (*mut u8, u64) {
        (self.bytes.as_mut_ptr(), self.bytes.len() as u64)
    }

    pub fn fail(&self, address: u32) {
        if self.fault.get().is_none() {
            self.fault.set(Some(address));
        }
    }

    pub fn take_fault(&self) -> Option<u32> {
        self.fault.take()
    }

    #[inline]
    fn range(&self, address: u32, size: usize) -> Option<&[u8]> {
        if address < START {
            return None;
        }
        self.bytes.get(address as usize..address as usize + size)
    }

    /// 範囲の外なら 0 を返し、`take_fault` で分かるようにする。
    #[inline]
    pub fn read<const SIZE: usize>(&self, address: u32) -> [u8; SIZE] {
        match self.range(address, SIZE).and_then(|bytes| bytes.first_chunk()) {
            Some(bytes) => *bytes,
            None => {
                self.fail(address);
                [0; SIZE]
            }
        }
    }

    #[inline]
    pub fn write<const SIZE: usize>(&mut self, address: u32, value: [u8; SIZE]) {
        match self.slice_mut(address, SIZE as u32) {
            Some(bytes) => bytes.copy_from_slice(&value),
            None => self.fail(address),
        }
    }

    pub fn byte(&self, address: u32) -> u8 {
        self.read::<1>(address)[0]
    }

    pub fn word(&self, address: u32) -> u16 {
        u16::from_le_bytes(self.read(address))
    }

    #[inline]
    pub fn long(&self, address: u32) -> u32 {
        u32::from_le_bytes(self.read(address))
    }

    #[inline]
    pub fn set_long(&mut self, address: u32, value: u32) {
        self.write(address, value.to_le_bytes());
    }

    pub fn slice(&self, address: u32, size: u32) -> Option<&[u8]> {
        self.range(address, size as usize)
    }

    #[inline]
    pub fn slice_mut(&mut self, address: u32, size: u32) -> Option<&mut [u8]> {
        if address < START {
            return None;
        }
        self.bytes
            .get_mut(address as usize..address as usize + size as usize)
    }

    pub fn write_all(&mut self, address: u32, bytes: &[u8]) {
        match self.slice_mut(address, bytes.len() as u32) {
            Some(place) => place.copy_from_slice(bytes),
            None => self.fail(address),
        }
    }

    pub fn copy(&mut self, from: u32, to: u32, size: u32) {
        if self.slice(from, size).is_none() || self.slice(to, size).is_none() {
            return self.fail(from.min(to));
        }
        let from = from as usize;
        self.bytes.copy_within(from..from + size as usize, to as usize);
    }

    /// 0 で終わる UTF-16 の文字列。
    pub fn wide_text(&self, address: u32) -> Vec<u16> {
        let units = (0..).map(|index| self.word(address.wrapping_add(index * 2)));
        units.take_while(|unit| *unit != 0).collect()
    }

    /// 0 で終わるバイトの並び。
    pub fn narrow_text(&self, address: u32) -> Vec<u8> {
        let bytes = (0..).map(|index| self.byte(address.wrapping_add(index)));
        bytes.take_while(|byte| *byte != 0).collect()
    }
}
