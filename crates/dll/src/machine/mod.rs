//! 中間コードを実行する。

pub mod fast;
pub mod float;
mod integer;
pub mod jit;
pub mod memory;
mod vector;

use float::FloatUnit;
use jit::Outcome;
use memory::Memory;

use crate::code::{Code, Condition, ECX, ESP, End, Place, Step, THREAD_AREA, UNKNOWN};

const CARRY: u32 = 0x1;
const PARITY: u32 = 0x4;
const ZERO: u32 = 0x40;
const SIGN: u32 = 0x80;
const DIRECTION: u32 = 0x400;
const OVERFLOW: u32 = 0x800;
/// 演算の結果で変わるもの。
const RESULTS: u32 = CARRY | PARITY | ZERO | SIGN | OVERFLOW;

/// ここから先のアドレスは、Rust で作った関数を表す。
pub const HOST: u32 = 0xf000_0000;

/// 実行を止めた理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// 関数を呼び出した。戻り先は、すでにスタックに積んである。
    Host(u32),
    /// メモリーの範囲の外を使った。
    Fault { address: u32, block: u32 },
    /// 決まった数のブロックを実行した。
    Yield,
    /// 実行できない命令に来た。
    Unsupported(u32),
    /// 命令のないところへ進んだ。
    Lost(u32),
}

/// 1 つのスレッドの状態。
#[derive(Clone, Copy)]
pub struct Registers {
    pub general: [u32; 8],
    pub next: u32,
    flags: u32,
    /// スレッドの領域の先頭。
    pub thread_area: u32,
    float: FloatUnit,
    /// SSE の 8 個と MMX の 8 個。
    vectors: [u128; 16],
    vector_control: u32,
}

impl Default for Registers {
    fn default() -> Self {
        Self {
            general: [0; 8],
            next: 0,
            flags: 0,
            thread_area: 0,
            float: FloatUnit::default(),
            vectors: [0; 16],
            vector_control: 0x1f80,
        }
    }
}

#[derive(Default)]
pub struct Machine {
    /// 次に `Yield` で止まるまでのブロックの数。
    pub budget: u32,
    pub memory: Memory,
    pub registers: Registers,
    pub codes: Vec<Code>,
    jit: jit::Jit,
}

impl Machine {
    #[inline]
    pub fn register(&self, number: u8) -> u32 {
        self.registers.general[usize::from(number & 7)]
    }

    #[inline]
    pub fn set_register(&mut self, number: u8, value: u32) {
        self.registers.general[usize::from(number & 7)] = value;
    }

    #[inline]
    fn address(&self, place: Place) -> u32 {
        let Place::Memory {
            base,
            index,
            shift,
            offset,
        } = place
        else {
            return 0;
        };
        let part = |number: u8| {
            self.registers
                .general
                .get(usize::from(number))
                .copied()
                .unwrap_or(0)
        };
        let start = if shift & THREAD_AREA != 0 {
            self.registers.thread_area
        } else {
            0
        };
        offset
            .wrapping_add(part(base))
            .wrapping_add(part(index) << (shift & 3))
            .wrapping_add(start)
    }

    #[inline]
    fn load(&self, place: Place, size: u8) -> u32 {
        match place {
            Place::Register(number) => match size {
                4 => self.register(number),
                2 => self.register(number) & 0xffff,
                _ => self.register(number) & 0xff,
            },
            Place::High(number) => self.register(number) >> 8 & 0xff,
            Place::Constant(value) => match size {
                4 => value,
                2 => value & 0xffff,
                _ => value & 0xff,
            },
            Place::Memory { .. } => {
                let address = self.address(place);
                match size {
                    4 => self.memory.long(address),
                    2 => self.memory.word(address).into(),
                    _ => self.memory.byte(address).into(),
                }
            }
            _ => 0,
        }
    }

    #[inline]
    fn store(&mut self, place: Place, size: u8, value: u32) {
        match place {
            Place::Register(number) => {
                let register = &mut self.registers.general[usize::from(number & 7)];
                *register = match size {
                    4 => value,
                    2 => *register & 0xffff_0000 | value & 0xffff,
                    _ => *register & 0xffff_ff00 | value & 0xff,
                };
            }
            Place::High(number) => {
                let register = &mut self.registers.general[usize::from(number & 7)];
                *register = *register & 0xffff_00ff | (value & 0xff) << 8;
            }
            Place::Memory { .. } => {
                let address = self.address(place);
                match size {
                    4 => self.memory.set_long(address, value),
                    2 => self.memory.write(address, (value as u16).to_le_bytes()),
                    _ => self.memory.write(address, [value as u8]),
                }
            }
            _ => {}
        }
    }

    #[inline]
    pub fn push(&mut self, value: u32) {
        let top = self.register(ESP).wrapping_sub(4);
        self.set_register(ESP, top);
        self.memory.set_long(top, value);
    }

    #[inline]
    pub fn pop(&mut self) -> u32 {
        let top = self.register(ESP);
        self.set_register(ESP, top.wrapping_add(4));
        self.memory.long(top)
    }

    fn holds(&mut self, condition: Condition) -> bool {
        let flags = self.registers.flags;
        let has = |flag: u32| flags & flag != 0;
        let is_less = || has(SIGN) != has(OVERFLOW);
        match condition {
            Condition::Overflow => has(OVERFLOW),
            Condition::NotOverflow => !has(OVERFLOW),
            Condition::Below => has(CARRY),
            Condition::AboveOrEqual => !has(CARRY),
            Condition::Equal => has(ZERO),
            Condition::NotEqual => !has(ZERO),
            Condition::BelowOrEqual => has(CARRY | ZERO),
            Condition::Above => !has(CARRY | ZERO),
            Condition::Sign => has(SIGN),
            Condition::NotSign => !has(SIGN),
            Condition::Parity => has(PARITY),
            Condition::NotParity => !has(PARITY),
            Condition::Less => is_less(),
            Condition::GreaterOrEqual => !is_less(),
            Condition::LessOrEqual => has(ZERO) || is_less(),
            Condition::Greater => !has(ZERO) && !is_less(),
            Condition::CountZero => self.register(ECX) == 0,
            Condition::Loop => {
                let count = self.register(ECX).wrapping_sub(1);
                self.set_register(ECX, count);
                count != 0
            }
        }
    }

    fn set_results(&mut self, flags: u32) {
        self.registers.flags = self.registers.flags & !RESULTS | flags;
    }

    fn run_step(&mut self, step: &Step) {
        if !(self.run_integer(step) || self.run_vector(step)) {
            self.run_float(step);
        }
    }

    /// `address` のブロックを探し、なければ直す。
    fn find_block(&mut self, address: u32) -> Option<(usize, u32)> {
        /// 1 つのブロックの機械語の、最大の長さ。
        const MAX_LENGTH: u32 = 2048;
        let owner = self.codes.iter().position(|code| code.contains(address))?;
        if let Some(block) = self.codes[owner].find(address) {
            return Some((owner, block));
        }
        let length = MAX_LENGTH.min(self.memory.end() - address);
        let bytes = self.memory.slice(address, length)?;
        Some((owner, self.codes[owner].translate(address, bytes)))
    }

    /// 関数の呼び出しなどで止まるまで、`registers.next` から実行する。
    pub fn run(&mut self) -> Exit {
        'search: loop {
            let address = self.registers.next;
            if address >= HOST {
                return Exit::Host(address);
            }
            let Some((owner, mut number)) = self.find_block(address) else {
                return Exit::Lost(address);
            };
            // 実行中は、中間コードを取り出しておく。
            let mut code = std::mem::take(&mut self.codes[owner]);
            let prepared = code.handlers.len();
            code.handlers
                .extend(code.steps[prepared..].iter().map(fast::handler));
            loop {
                if let Some(region) = self.jit.region(owner, &code, number) {
                    let outcome = region.run(self);
                    let next = self.registers.next;
                    if outcome == Outcome::Continue
                        && let Some(found) = code.find(next)
                    {
                        number = found;
                        continue;
                    }
                    self.codes[owner] = code;
                    match outcome {
                        Outcome::Continue => continue 'search,
                        Outcome::Yield => return Exit::Yield,
                        Outcome::Fault => {
                            let address = self.memory.take_fault().unwrap_or(0);
                            return Exit::Fault { address, block: next };
                        }
                        Outcome::Unsupported => return Exit::Unsupported(next),
                    }
                }
                let block = &code.blocks[number as usize];
                self.budget = self.budget.wrapping_sub(1);
                if self.budget == 0 {
                    self.registers.next = block.address;
                    self.codes[owner] = code;
                    return Exit::Yield;
                }
                let range = block.steps.start as usize..block.steps.end as usize;
                for (step, handler) in code.steps[range.clone()].iter().zip(&code.handlers[range]) {
                    handler(self, step);
                }
                let (mut link, mut next) = (None, block.next);
                match block.end {
                    End::Next => link = Some(1),
                    End::Jump => (link, next) = (Some(0), block.target),
                    End::Branch(condition) => {
                        if self.holds(condition) {
                            (link, next) = (Some(0), block.target);
                        } else {
                            link = Some(1);
                        }
                    }
                    End::Call => {
                        self.push(block.next);
                        (link, next) = (Some(0), block.target);
                    }
                    End::JumpTo(place) => next = self.load(place, 4),
                    End::CallTo(place) => {
                        next = self.load(place, 4);
                        self.push(block.next);
                    }
                    End::Return(size) => {
                        next = self.pop();
                        let top = self.register(ESP).wrapping_add(size.into());
                        self.set_register(ESP, top);
                    }
                    End::Unsupported => {}
                }
                let fault = self.memory.take_fault();
                if fault.is_some() || block.end == End::Unsupported {
                    let block = if fault.is_some() {
                        block.address
                    } else {
                        block.next
                    };
                    self.codes[owner] = code;
                    return match fault {
                        Some(address) => Exit::Fault { address, block },
                        None => Exit::Unsupported(block),
                    };
                }
                let known = link
                    .map(|link: usize| block.links[link])
                    .filter(|known| *known != UNKNOWN);
                let Some(known) = known.or_else(|| code.find(next)) else {
                    self.codes[owner] = code;
                    self.registers.next = next;
                    continue 'search;
                };
                if let Some(link) = link {
                    code.blocks[number as usize].links[link] = known;
                }
                number = known;
            }
        }
    }
}

#[cfg(test)]
mod jit_tests;
#[cfg(test)]
mod tests;
