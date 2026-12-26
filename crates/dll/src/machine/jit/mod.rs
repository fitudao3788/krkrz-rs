//! よく実行するブロックを、つながっているものとまとめて機械語にする。
//!
//! 機械語を作れないところでは、何もしないで解釈にまかせる。iOS は、実行時に機械語を作れない。

#[cfg(not(target_os = "ios"))]
mod compiler;
#[cfg(target_os = "ios")]
#[path = "unavailable.rs"]
mod compiler;
#[cfg(not(target_os = "ios"))]
mod emit;
#[cfg(not(target_os = "ios"))]
mod float;
#[cfg(not(target_os = "ios"))]
mod operations;
#[cfg(not(target_os = "ios"))]
mod vector;

use std::sync::atomic::{AtomicBool, Ordering};

use super::Machine;
use crate::code::Code;
use compiler::Compiler;

/// この回数実行したブロックを、機械語にする。
pub(super) const HOT: u32 = 512;

static IS_ENABLED: AtomicBool = AtomicBool::new(true);

/// 機械語を作るかどうかを決める。この後に始める実行から使う。
pub fn set_enabled(is_enabled: bool) {
    IS_ENABLED.store(is_enabled, Ordering::Relaxed);
}

/// 機械語にした部分を抜けた理由。続きのアドレスは、`registers.next` にある。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Outcome {
    Continue,
    Yield,
    /// メモリーの範囲の外を使った。`registers.next` はそのブロック。
    Fault,
    /// 実行できない命令に来た。`registers.next` はその場所。
    Unsupported,
}

type Function = unsafe extern "C" fn(*mut Machine, *mut u8, u64) -> u32;

#[derive(Clone, Copy)]
pub struct Region(Function);

impl Region {
    pub fn run(self, machine: &mut Machine) -> Outcome {
        let (base, length) = machine.memory.raw();
        // SAFETY: 機械語は `base` から `length` バイトの中だけを読み書きする。
        // 実行中に呼ぶのは命令の解釈だけで、メモリーの大きさは変わらない。
        match unsafe { (self.0)(machine, base, length) } {
            0 => Outcome::Continue,
            1 => Outcome::Yield,
            2 => Outcome::Fault,
            _ => Outcome::Unsupported,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Slot {
    runs: u32,
    region: Option<Region>,
}

/// 1 つの `Machine` の機械語。
#[derive(Default)]
pub struct Jit {
    /// `Code` の番号とブロックの番号ごと。
    slots: Vec<Vec<Slot>>,
    compiler: Option<Compiler>,
    /// この環境では機械語を作れない。
    is_unavailable: bool,
}

impl Jit {
    /// `code` の `number` 番目から始まる機械語。まだ作らないなら `None`。
    #[inline]
    pub fn region(&mut self, owner: usize, code: &Code, number: u32) -> Option<Region> {
        let number_index = number as usize;
        if let Some(slot) = self.slots.get(owner).and_then(|slots| slots.get(number_index)) {
            if let Some(region) = slot.region {
                return Some(region);
            }
            if slot.runs > HOT {
                return None;
            }
        }
        self.count(owner, code, number)
    }

    #[cfg(test)]
    pub fn disable(&mut self) {
        self.is_unavailable = true;
    }

    /// 作った機械語の数。
    #[cfg(test)]
    pub fn compiled(&self) -> usize {
        let slots = self.slots.iter().flatten();
        slots.filter(|slot| slot.region.is_some()).count()
    }

    #[cold]
    fn count(&mut self, owner: usize, code: &Code, number: u32) -> Option<Region> {
        if self.is_unavailable || !IS_ENABLED.load(Ordering::Relaxed) {
            return None;
        }
        if self.slots.len() <= owner {
            self.slots.resize_with(owner + 1, Vec::new);
        }
        let slots = &mut self.slots[owner];
        if slots.len() < code.blocks.len() {
            slots.resize(code.blocks.len(), Slot::default());
        }
        let slot = &mut slots[number as usize];
        slot.runs += 1;
        if slot.runs != HOT {
            return None;
        }
        if self.compiler.is_none() {
            self.compiler = Compiler::new();
            self.is_unavailable = self.compiler.is_none();
        }
        // 作れなかったブロックは、解釈を続ける。
        slot.region = self.compiler.as_mut()?.compile(code, number).map(Region);
        slot.region
    }
}
