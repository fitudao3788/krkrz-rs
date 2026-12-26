//! 整数の演算。

use super::{CARRY, DIRECTION, Machine, OVERFLOW, PARITY, RESULTS, SIGN, ZERO};
use crate::code::{Condition, EAX, EBP, EBX, ECX, EDI, EDX, ESI, ESP, Operation, Place, Step};

fn bits(size: u8) -> u32 {
    u32::from(size) * 8
}

fn mask(size: u8) -> u32 {
    u32::MAX >> (32 - bits(size))
}

fn sign_bit(size: u8) -> u32 {
    1 << (bits(size) - 1)
}

fn signed(value: u32, size: u8) -> i32 {
    let shift = 32 - bits(size);
    ((value << shift) as i32) >> shift
}

/// 値だけで決まる状態。
pub(super) fn value_flags(value: u32, size: u8) -> u32 {
    let value = value & mask(size);
    let mut flags = 0;
    if value == 0 {
        flags |= ZERO;
    }
    if value & sign_bit(size) != 0 {
        flags |= SIGN;
    }
    if (value as u8).count_ones().is_multiple_of(2) {
        flags |= PARITY;
    }
    flags
}

fn flag(is_set: bool, flag: u32) -> u32 {
    if is_set { flag } else { 0 }
}

/// 足した値と状態。
pub(super) fn add(left: u32, right: u32, carry: u32, size: u8) -> (u32, u32) {
    let mask = mask(size);
    let (left, right) = (left & mask, right & mask);
    let sum = u64::from(left) + u64::from(right) + u64::from(carry);
    let value = sum as u32 & mask;
    let flags = value_flags(value, size)
        | flag(sum > u64::from(mask), CARRY)
        | flag((left ^ value) & (right ^ value) & sign_bit(size) != 0, OVERFLOW);
    (value, flags)
}

/// 引いた値と状態。
pub(super) fn subtract(left: u32, right: u32, borrow: u32, size: u8) -> (u32, u32) {
    let mask = mask(size);
    let (left, right) = (left & mask, right & mask);
    let value = left.wrapping_sub(right).wrapping_sub(borrow) & mask;
    let flags = value_flags(value, size)
        | flag(u64::from(left) < u64::from(right) + u64::from(borrow), CARRY)
        | flag((left ^ right) & (left ^ value) & sign_bit(size) != 0, OVERFLOW);
    (value, flags)
}

impl Machine {
    fn carry(&self) -> u32 {
        self.registers.flags & CARRY
    }

    /// 2 つの値から `to` を求める演算。
    #[inline]
    fn combine(&mut self, step: &Step, operation: impl Fn(u32, u32) -> (u32, u32)) {
        let (value, flags) = operation(self.load(step.to, step.size), self.load(step.from, step.size));
        self.store(step.to, step.size, value);
        if step.sets_flags {
            self.set_results(flags);
        }
    }

    #[inline]
    fn combine_bits(&mut self, step: &Step, operation: impl Fn(u32, u32) -> u32) {
        let value = operation(self.load(step.to, step.size), self.load(step.from, step.size));
        self.store(step.to, step.size, value);
        if step.sets_flags {
            self.set_results(value_flags(value, step.size));
        }
    }

    fn shift(&mut self, step: &Step) {
        let size = step.size;
        let count = self.load(step.from, 1) & 31;
        if count == 0 {
            return;
        }
        let value = self.load(step.to, size);
        let width = bits(size);
        let wide = u64::from(value);
        let (result, carry, overflow) = match step.operation {
            Operation::ShiftLeft => {
                let shifted = wide << count;
                let result = shifted as u32 & mask(size);
                let carry = shifted >> width & 1 != 0;
                (result, carry, (result & sign_bit(size) != 0) != carry)
            }
            Operation::ShiftRight => (
                (wide >> count) as u32,
                wide >> (count - 1) & 1 != 0,
                value & sign_bit(size) != 0,
            ),
            _ => {
                let value = i64::from(signed(value, size));
                (
                    (value >> count) as u32 & mask(size),
                    value >> (count - 1) & 1 != 0,
                    false,
                )
            }
        };
        self.store(step.to, size, result);
        self.set_results(value_flags(result, size) | flag(carry, CARRY) | flag(overflow, OVERFLOW));
    }

    fn rotate(&mut self, step: &Step) {
        let size = step.size;
        let width = bits(size);
        let count = self.load(step.from, 1) & 31;
        if count == 0 {
            return;
        }
        let value = self.load(step.to, size);
        let top = sign_bit(size);
        let (result, carry) = match step.operation {
            Operation::RotateLeft => {
                let count = count % width;
                let wide = u64::from(value) | u64::from(value) << width;
                let result = (wide >> (width - count)) as u32 & mask(size);
                (result, result & 1 != 0)
            }
            Operation::RotateRight => {
                let count = count % width;
                let wide = u64::from(value) | u64::from(value) << width;
                let result = (wide >> count) as u32 & mask(size);
                (result, result & top != 0)
            }
            // 桁あふれの印を含めて回す。
            operation => {
                let count = count % (width + 1);
                let whole = u64::from(value) | u64::from(self.carry()) << width;
                let full = (1u64 << (width + 1)) - 1;
                let rotated = if operation == Operation::RotateLeftCarry {
                    (whole << count | whole >> (width + 1 - count)) & full
                } else {
                    (whole >> count | whole << (width + 1 - count)) & full
                };
                (rotated as u32 & mask(size), rotated >> width & 1 != 0)
            }
        };
        let is_left = matches!(step.operation, Operation::RotateLeft | Operation::RotateLeftCarry);
        let overflow = if is_left {
            (result & top != 0) != carry
        } else {
            (result & top != 0) != (result & top >> 1 != 0)
        };
        self.store(step.to, size, result);
        let flags = self.registers.flags & !(CARRY | OVERFLOW);
        self.registers.flags = flags | flag(carry, CARRY) | flag(overflow, OVERFLOW);
    }

    fn shift_double(&mut self, step: &Step) {
        let size = step.size;
        let width = bits(size);
        let count = self.load(step.third, 1) & 31;
        if count == 0 {
            return;
        }
        let (value, filler) = (self.load(step.to, size), self.load(step.from, size));
        let (result, carry) = if step.operation == Operation::ShiftLeftDouble {
            let wide = u64::from(value) << width | u64::from(filler);
            let shifted = wide << count >> width;
            (
                shifted as u32 & mask(size),
                value >> width.wrapping_sub(count) & 1 != 0,
            )
        } else {
            let wide = u64::from(filler) << width | u64::from(value);
            ((wide >> count) as u32 & mask(size), value >> (count - 1) & 1 != 0)
        };
        self.store(step.to, size, result);
        let overflow = (result ^ value) & sign_bit(size) != 0;
        self.set_results(value_flags(result, size) | flag(carry, CARRY) | flag(overflow, OVERFLOW));
    }

    /// `eax` と `edx` に分けて置く。
    fn store_wide(&mut self, value: u64, size: u8) {
        if size == 1 {
            self.store(Place::Register(EAX), 2, value as u32);
        } else {
            self.store(Place::Register(EAX), size, value as u32);
            self.store(Place::Register(EDX), size, (value >> bits(size)) as u32);
        }
    }

    fn load_wide(&self, size: u8) -> u64 {
        if size == 1 {
            return self.load(Place::Register(EAX), 2).into();
        }
        let high = self.load(Place::Register(EDX), size);
        u64::from(high) << bits(size) | u64::from(self.load(Place::Register(EAX), size))
    }

    fn multiply(&mut self, step: &Step) {
        let size = step.size;
        let (left, right) = (self.load(Place::Register(EAX), size), self.load(step.to, size));
        let is_large = if step.operation == Operation::Multiply {
            let product = u64::from(left) * u64::from(right);
            self.store_wide(product, size);
            product > u64::from(mask(size))
        } else {
            let product = i64::from(signed(left, size)) * i64::from(signed(right, size));
            self.store_wide(product as u64, size);
            product != i64::from(signed(product as u32, size))
        };
        self.set_results(flag(is_large, CARRY | OVERFLOW));
    }

    /// 0 での割り算と、入りきらない答えは、0 で割ったものとして扱う。
    fn divide(&mut self, step: &Step) {
        let size = step.size;
        let (value, by) = (self.load_wide(size), self.load(step.to, size));
        let answer = if step.operation == Operation::Divide {
            let by = u64::from(by);
            let quotient = value
                .checked_div(by)
                .filter(|quotient| *quotient <= mask(size).into());
            quotient.map(|quotient| (quotient as u32, (value % by) as u32))
        } else {
            let shift = 64 - 2 * bits(size);
            let value = (value << shift) as i64 >> shift;
            let by = i64::from(signed(by, size));
            let quotient = value.checked_div(by);
            let quotient = quotient.filter(|quotient| *quotient == i64::from(signed(*quotient as u32, size)));
            quotient.map(|quotient| (quotient as u32, (value % by) as u32))
        };
        let Some((quotient, remainder)) = answer else {
            // 読めない場所を読ませて、異常として止める。
            self.memory.byte(0);
            return;
        };
        self.store(Place::Register(EAX), size, quotient);
        if size == 1 {
            self.store(Place::High(EAX), 1, remainder);
        } else {
            self.store(Place::Register(EDX), size, remainder);
        }
    }

    fn change_bit(&mut self, step: &Step) {
        let size = step.size;
        let number = self.load(step.from, size);
        let bit = 1 << (number % bits(size));
        // メモリーの場合は、番号が大きければ先のバイトを使う。
        let place = match (step.to, step.from) {
            (Place::Memory { .. }, Place::Register(_)) => {
                let distance = (signed(number, size) >> bits(size).trailing_zeros()) * i32::from(size);
                Place::Memory {
                    base: 8,
                    index: 8,
                    shift: 0,
                    offset: self.address(step.to).wrapping_add_signed(distance),
                }
            }
            (place, _) => place,
        };
        let value = self.load(place, size);
        let changed = match step.operation {
            Operation::BitSet => value | bit,
            Operation::BitReset => value & !bit,
            Operation::BitFlip => value ^ bit,
            _ => value,
        };
        if step.operation != Operation::BitTest {
            self.store(place, size, changed);
        }
        self.registers.flags = self.registers.flags & !CARRY | flag(value & bit != 0, CARRY);
    }

    fn run_string(&mut self, step: &Step) {
        const STOPS_AT_DIFFERENCE: u8 = 1;
        const STOPS_AT_MATCH: u8 = 2;
        const ONCE: u8 = 4;
        let size = step.size;
        let is_once = step.detail == ONCE;
        let is_backward = self.registers.flags & DIRECTION != 0;
        let distance = if is_backward {
            -i32::from(size)
        } else {
            size.into()
        };
        let uses = |operations: &[Operation]| operations.contains(&step.operation);
        let reads = uses(&[
            Operation::CopyString,
            Operation::LoadString,
            Operation::CompareString,
        ]);
        let has_destination = step.operation != Operation::LoadString;
        // よく使われる、前から順に写す場合と埋める場合は、まとめて行う。
        let count = if is_once { 1 } else { self.register(ECX) };
        let bytes = count.wrapping_mul(size.into());
        let (source, destination) = (self.register(ESI), self.register(EDI));
        if !is_once && !is_backward && bytes >= 16 {
            let is_separate = destination.wrapping_sub(source) >= bytes;
            let is_done = match step.operation {
                Operation::CopyString if is_separate => {
                    self.memory.copy(source, destination, bytes);
                    self.set_register(ESI, source.wrapping_add(bytes));
                    true
                }
                Operation::StoreString => {
                    let value = self.register(EAX).to_le_bytes();
                    if let Some(place) = self.memory.slice_mut(destination, bytes) {
                        for item in place.chunks_exact_mut(size.into()) {
                            item.copy_from_slice(&value[..size.into()]);
                        }
                    } else {
                        self.memory.byte(0);
                    }
                    true
                }
                _ => false,
            };
            if is_done {
                self.set_register(EDI, destination.wrapping_add(bytes));
                self.set_register(ECX, 0);
                return;
            }
        }
        let at = |number: u8| Place::Memory {
            base: number,
            index: 8,
            shift: 0,
            offset: 0,
        };
        let accumulator = Place::Register(EAX);
        let mut left = count;
        while left > 0 {
            left -= 1;
            let mut difference = None;
            match step.operation {
                Operation::CopyString => {
                    let value = self.load(at(ESI), size);
                    self.store(at(EDI), size, value);
                }
                Operation::StoreString => self.store(at(EDI), size, self.register(EAX)),
                Operation::LoadString => {
                    let value = self.load(at(ESI), size);
                    self.store(accumulator, size, value);
                }
                Operation::CompareString => {
                    difference = Some((self.load(at(ESI), size), self.load(at(EDI), size)));
                }
                _ => difference = Some((self.load(accumulator, size), self.load(at(EDI), size))),
            }
            if reads {
                let next = self.register(ESI).wrapping_add_signed(distance);
                self.set_register(ESI, next);
            }
            if has_destination {
                let next = self.register(EDI).wrapping_add_signed(distance);
                self.set_register(EDI, next);
            }
            if let Some((first, second)) = difference {
                self.set_results(subtract(first, second, 0, size).1);
                let is_same = first == second;
                if step.detail == STOPS_AT_DIFFERENCE && !is_same || step.detail == STOPS_AT_MATCH && is_same
                {
                    break;
                }
            }
        }
        if !is_once {
            self.set_register(ECX, left);
        }
    }

    fn identify(&mut self) {
        const VENDOR: [u32; 3] = [0x756e_6547, 0x6c65_746e, 0x4965_6e69];
        // 浮動小数点、時計、CMPXCHG8B、CMOV、MMX、FXSR、SSE、SSE2。
        const FEATURES: u32 = 1 | 1 << 4 | 1 << 8 | 1 << 15 | 1 << 23 | 1 << 24 | 1 << 25 | 1 << 26;
        let answer = match self.register(EAX) {
            0 => [1, VENDOR[0], VENDOR[2], VENDOR[1]],
            1 => [0x6_0f00, 0, 0, FEATURES],
            _ => [0; 4],
        };
        for (number, value) in [EAX, EBX, ECX, EDX].into_iter().zip(answer) {
            self.set_register(number, value);
        }
    }

    /// 整数の演算でなければ、何もせず偽を返す。
    #[inline]
    pub(super) fn run_integer(&mut self, step: &Step) -> bool {
        let size = step.size;
        match step.operation {
            Operation::Move => {
                let value = self.load(step.from, size);
                self.store(step.to, size, value);
            }
            Operation::MoveZero => {
                let value = self.load(step.from, step.detail);
                self.store(step.to, size, value);
            }
            Operation::MoveSigned => {
                let value = signed(self.load(step.from, step.detail), step.detail) as u32;
                self.store(step.to, size, value);
            }
            Operation::Address => {
                let Place::Memory {
                    base,
                    index,
                    shift,
                    offset,
                } = step.from
                else {
                    return true;
                };
                // `lea` は、スレッドの領域を足さない。
                let shift = shift & 3;
                let value = self.address(Place::Memory {
                    base,
                    index,
                    shift,
                    offset,
                });
                self.store(step.to, size, value);
            }
            Operation::Push => {
                let value = self.load(step.to, 4);
                self.push(value);
            }
            Operation::Pop => {
                let value = self.pop();
                self.store(step.to, 4, value);
            }
            Operation::Add => self.combine(step, |left, right| add(left, right, 0, size)),
            Operation::Subtract => self.combine(step, |left, right| subtract(left, right, 0, size)),
            Operation::AddCarry => {
                let carry = self.carry();
                self.combine(step, |left, right| add(left, right, carry, size));
            }
            Operation::SubtractBorrow => {
                let carry = self.carry();
                self.combine(step, |left, right| subtract(left, right, carry, size));
            }
            Operation::Compare => {
                let (left, right) = (self.load(step.to, size), self.load(step.from, size));
                if step.sets_flags {
                    self.set_results(subtract(left, right, 0, size).1);
                }
            }
            Operation::Test => {
                let value = self.load(step.to, size) & self.load(step.from, size);
                if step.sets_flags {
                    self.set_results(value_flags(value, size));
                }
            }
            Operation::And => self.combine_bits(step, |left, right| left & right),
            Operation::Or => self.combine_bits(step, |left, right| left | right),
            Operation::Xor => self.combine_bits(step, |left, right| left ^ right),
            Operation::Increment | Operation::Decrement => {
                let value = self.load(step.to, size);
                let (value, flags) = if step.operation == Operation::Increment {
                    add(value, 1, 0, size)
                } else {
                    subtract(value, 1, 0, size)
                };
                self.store(step.to, size, value);
                if step.sets_flags {
                    self.set_results(flags & !CARRY | self.carry());
                }
            }
            Operation::Negate => {
                let (value, flags) = subtract(0, self.load(step.to, size), 0, size);
                self.store(step.to, size, value);
                self.set_results(flags);
            }
            Operation::Not => {
                let value = !self.load(step.to, size);
                self.store(step.to, size, value);
            }
            Operation::ShiftLeft | Operation::ShiftRight | Operation::ShiftRightSigned => self.shift(step),
            Operation::RotateLeft
            | Operation::RotateRight
            | Operation::RotateLeftCarry
            | Operation::RotateRightCarry => self.rotate(step),
            Operation::ShiftLeftDouble | Operation::ShiftRightDouble => self.shift_double(step),
            Operation::Multiply | Operation::MultiplySigned => self.multiply(step),
            Operation::MultiplyLow => {
                let (left, right) = if step.third == Place::None {
                    (step.to, step.from)
                } else {
                    (step.from, step.third)
                };
                let left = i64::from(signed(self.load(left, size), size));
                let product = left * i64::from(signed(self.load(right, size), size));
                self.store(step.to, size, product as u32);
                let is_large = product != i64::from(signed(product as u32, size));
                self.set_results(flag(is_large, CARRY | OVERFLOW));
            }
            Operation::Divide | Operation::DivideSigned => self.divide(step),
            Operation::SignExtend => {
                let half = size / 2;
                let value = signed(self.load(Place::Register(EAX), half), half) as u32;
                self.store(Place::Register(EAX), size, value);
            }
            Operation::SignExtendDouble => {
                let value = signed(self.load(Place::Register(EAX), size), size) >> 31;
                self.store(Place::Register(EDX), size, value as u32);
            }
            Operation::SetIf | Operation::MoveIf => {
                let condition = Condition::from_number(step.detail);
                let holds = condition.is_some_and(|condition| self.holds(condition));
                if step.operation == Operation::SetIf {
                    self.store(step.to, 1, holds.into());
                } else if holds {
                    let value = self.load(step.from, size);
                    self.store(step.to, size, value);
                }
            }
            Operation::SwapBytes => {
                let value = self.load(step.to, 4).swap_bytes();
                self.store(step.to, 4, value);
            }
            Operation::Exchange => {
                let (left, right) = (self.load(step.to, size), self.load(step.from, size));
                self.store(step.to, size, right);
                self.store(step.from, size, left);
            }
            Operation::ExchangeAdd => {
                let (left, right) = (self.load(step.to, size), self.load(step.from, size));
                let (value, flags) = add(left, right, 0, size);
                self.store(step.from, size, left);
                self.store(step.to, size, value);
                self.set_results(flags);
            }
            Operation::CompareExchange => {
                let value = self.load(step.to, size);
                let expected = self.load(Place::Register(EAX), size);
                self.set_results(subtract(expected, value, 0, size).1);
                if value == expected {
                    let new = self.load(step.from, size);
                    self.store(step.to, size, new);
                } else {
                    self.store(Place::Register(EAX), size, value);
                }
            }
            Operation::CompareExchange8 => {
                let address = self.address(step.to);
                let value = u64::from_le_bytes(self.memory.read(address));
                let is_same = value == self.load_wide(4);
                if is_same {
                    let new = u64::from(self.register(ECX)) << 32 | u64::from(self.register(EBX));
                    self.memory.write(address, new.to_le_bytes());
                } else {
                    self.store_wide(value, 4);
                }
                self.registers.flags = self.registers.flags & !ZERO | flag(is_same, ZERO);
            }
            Operation::BitTest | Operation::BitSet | Operation::BitReset | Operation::BitFlip => {
                self.change_bit(step);
            }
            Operation::ScanForward | Operation::ScanReverse => {
                let value = self.load(step.from, size);
                if value != 0 {
                    let place = if step.operation == Operation::ScanForward {
                        value.trailing_zeros()
                    } else {
                        value.ilog2()
                    };
                    self.store(step.to, size, place);
                }
                self.registers.flags = self.registers.flags & !ZERO | flag(value == 0, ZERO);
            }
            Operation::Leave => {
                self.set_register(ESP, self.register(EBP));
                let value = self.pop();
                self.set_register(EBP, value);
            }
            Operation::PushFlags => self.push(self.registers.flags | 0x202),
            Operation::PopFlags => {
                self.registers.flags = self.pop() & (RESULTS | DIRECTION);
            }
            Operation::PushAll => {
                let general = self.registers.general;
                general.into_iter().for_each(|value| self.push(value));
            }
            Operation::PopAll => {
                for number in (0..8).rev() {
                    let value = self.pop();
                    if number != ESP {
                        self.set_register(number, value);
                    }
                }
            }
            Operation::ClearCarry => self.registers.flags &= !CARRY,
            Operation::SetCarry => self.registers.flags |= CARRY,
            Operation::FlipCarry => self.registers.flags ^= CARRY,
            Operation::ClearDirection => self.registers.flags &= !DIRECTION,
            Operation::SetDirection => self.registers.flags |= DIRECTION,
            Operation::StoreFlags => {
                self.store(Place::High(EAX), 1, self.registers.flags & 0xff | 2);
            }
            Operation::LoadFlags => {
                let value = self.load(Place::High(EAX), 1);
                let changed = CARRY | PARITY | ZERO | SIGN;
                self.registers.flags = self.registers.flags & !changed | value & changed;
            }
            Operation::CopyString
            | Operation::StoreString
            | Operation::LoadString
            | Operation::CompareString
            | Operation::ScanString => self.run_string(step),
            Operation::Identify => self.identify(),
            Operation::TimeStamp => {
                static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
                let time = START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64;
                self.store_wide(time, 4);
            }
            Operation::Nothing => {}
            _ => return false,
        }
        true
    }
}
