//! 整数の命令と状態 (フラグ) を機械語にする。ほかの命令は解釈にまかせる。

use cranelift_codegen::ir::{InstBuilder, Value, condcodes::IntCC, types};

use super::emit::Emit;
use crate::{
    code::{Condition, EAX, EBP, ECX, EDX, ESP, Operation, Place, Step},
    machine::{CARRY, OVERFLOW, PARITY, RESULTS, SIGN, ZERO},
};

/// 値が汎用レジスターかメモリーにあるか、定数。
fn is_general(place: Place) -> bool {
    !matches!(place, Place::Vector(_) | Place::Stack(_))
}

impl Emit<'_> {
    fn has(&mut self, flag: u32) -> Value {
        let flags = self.builder.use_var(self.flags);
        let value = self.builder.ins().band_imm_s(flags, i64::from(flag));
        self.builder.ins().icmp_imm_s(IntCC::NotEqual, value, 0)
    }

    pub fn holds(&mut self, condition: Condition) -> Value {
        use Condition as C;
        let not = |emit: &mut Self, value: Value| emit.builder.ins().bxor_imm_s(value, 1);
        let less = |emit: &mut Self| {
            let (sign, overflow) = (emit.has(SIGN), emit.has(OVERFLOW));
            emit.builder.ins().bxor(sign, overflow)
        };
        match condition {
            C::Overflow => self.has(OVERFLOW),
            C::Below => self.has(CARRY),
            C::Equal => self.has(ZERO),
            C::BelowOrEqual => self.has(CARRY | ZERO),
            C::Sign => self.has(SIGN),
            C::Parity => self.has(PARITY),
            C::Less => less(self),
            C::LessOrEqual => {
                let (zero, less) = (self.has(ZERO), less(self));
                self.builder.ins().bor(zero, less)
            }
            C::NotOverflow => {
                let v = self.has(OVERFLOW);
                not(self, v)
            }
            C::AboveOrEqual => {
                let v = self.has(CARRY);
                not(self, v)
            }
            C::NotEqual => {
                let v = self.has(ZERO);
                not(self, v)
            }
            C::Above => {
                let v = self.has(CARRY | ZERO);
                not(self, v)
            }
            C::NotSign => {
                let v = self.has(SIGN);
                not(self, v)
            }
            C::NotParity => {
                let v = self.has(PARITY);
                not(self, v)
            }
            C::GreaterOrEqual => {
                let v = less(self);
                not(self, v)
            }
            C::Greater => {
                let v = self.holds(C::LessOrEqual);
                not(self, v)
            }
            C::CountZero => {
                let count = self.register(ECX);
                self.builder.ins().icmp_imm_s(IntCC::Equal, count, 0)
            }
            C::Loop => {
                let count = self.register(ECX);
                let count = self.builder.ins().iadd_imm_s(count, -1);
                self.builder.def_var(self.registers[ECX as usize], count);
                self.builder.ins().icmp_imm_s(IntCC::NotEqual, count, 0)
            }
        }
    }

    fn bit(&mut self, is_set: Value, flag: u32) -> Value {
        let wide = self.builder.ins().uextend(types::I32, is_set);
        self.builder.ins().imul_imm_s(wide, i64::from(flag))
    }

    /// 値だけで決まる状態に `others` を加えて記録する。`keep` は変えないもの。
    fn set_flags(&mut self, value: Value, size: u8, others: &[Value], keep: u32) {
        let value = self.masked(value, size);
        let zero = self.builder.ins().icmp_imm_s(IntCC::Equal, value, 0);
        let mut new = self.bit(zero, ZERO);
        let sign = self.builder.ins().ushr_imm_u(value, i64::from(size) * 8 - 1);
        let sign = self
            .builder
            .ins()
            .ishl_imm_u(sign, i64::from(SIGN.trailing_zeros()));
        new = self.builder.ins().bor(new, sign);
        let low = self.builder.ins().band_imm_s(value, 0xff);
        let count = self.builder.ins().popcnt(low);
        let odd = self.builder.ins().band_imm_s(count, 1);
        let even = self.builder.ins().bxor_imm_s(odd, 1);
        let parity = self
            .builder
            .ins()
            .ishl_imm_u(even, i64::from(PARITY.trailing_zeros()));
        new = self.builder.ins().bor(new, parity);
        for other in others {
            new = self.builder.ins().bor(new, *other);
        }
        let old = self.builder.use_var(self.flags);
        let old = self.builder.ins().band_imm_s(old, i64::from(!(RESULTS & !keep)));
        let new = self.builder.ins().band_imm_s(new, i64::from(!keep));
        let flags = self.builder.ins().bor(old, new);
        self.builder.def_var(self.flags, flags);
    }

    fn add(&mut self, step: &Step, left: Value, right: Value, carry: Option<Value>, keep: u32) -> Value {
        let size = step.size;
        let mut sum = self.builder.ins().iadd(left, right);
        if let Some(carry) = carry {
            sum = self.builder.ins().iadd(sum, carry);
        }
        if step.sets_flags {
            let wide_left = self.builder.ins().uextend(types::I64, left);
            let wide_right = self.builder.ins().uextend(types::I64, right);
            let mut wide = self.builder.ins().iadd(wide_left, wide_right);
            if let Some(carry) = carry {
                let carry = self.builder.ins().uextend(types::I64, carry);
                wide = self.builder.ins().iadd(wide, carry);
            }
            let out = self.builder.ins().ushr_imm_u(wide, i64::from(size) * 8);
            let out = self.builder.ins().ireduce(types::I32, out);
            let out = self.builder.ins().band_imm_s(out, 1);
            let a = self.builder.ins().bxor(left, sum);
            let b = self.builder.ins().bxor(right, sum);
            let both = self.builder.ins().band(a, b);
            let over = self.overflow_bit(both, size);
            self.set_flags(sum, size, &[out, over], keep);
        }
        sum
    }

    fn overflow_bit(&mut self, value: Value, size: u8) -> Value {
        let top = self.builder.ins().ushr_imm_u(value, i64::from(size) * 8 - 1);
        let top = self.builder.ins().band_imm_s(top, 1);
        self.builder
            .ins()
            .ishl_imm_u(top, i64::from(OVERFLOW.trailing_zeros()))
    }

    fn subtract(
        &mut self,
        step: &Step,
        left: Value,
        right: Value,
        borrow: Option<Value>,
        keep: u32,
    ) -> Value {
        let size = step.size;
        let mut difference = self.builder.ins().isub(left, right);
        if let Some(borrow) = borrow {
            difference = self.builder.ins().isub(difference, borrow);
        }
        if step.sets_flags {
            let under = match borrow {
                None => self.builder.ins().icmp(IntCC::UnsignedLessThan, left, right),
                Some(borrow) => {
                    let less = self.builder.ins().icmp(IntCC::UnsignedLessThan, left, right);
                    let same = self.builder.ins().icmp(IntCC::Equal, left, right);
                    let taken = self.builder.ins().icmp_imm_s(IntCC::NotEqual, borrow, 0);
                    let same = self.builder.ins().band(same, taken);
                    self.builder.ins().bor(less, same)
                }
            };
            let under = self.builder.ins().uextend(types::I32, under);
            let a = self.builder.ins().bxor(left, right);
            let b = self.builder.ins().bxor(left, difference);
            let both = self.builder.ins().band(a, b);
            let over = self.overflow_bit(both, size);
            self.set_flags(difference, size, &[under, over], keep);
        }
        difference
    }

    pub fn step(&mut self, step: &Step) {
        use Operation as O;
        let size = step.size;
        if self.vector_step(step) || self.float_step(step) {
            return;
        }
        if !matches!(size, 1 | 2 | 4) || ![step.to, step.from, step.third].into_iter().all(is_general) {
            return self.call_interpreter(step);
        }
        match step.operation {
            O::Move => {
                let value = self.load(step.from, size);
                self.store(step.to, size, value);
            }
            O::MoveZero => {
                let value = self.load(step.from, step.detail);
                self.store(step.to, size, value);
            }
            O::MoveSigned => {
                let value = self.load(step.from, step.detail);
                let shift = 32 - i64::from(step.detail) * 8;
                let value = self.builder.ins().ishl_imm_u(value, shift);
                let value = self.builder.ins().sshr_imm_u(value, shift);
                self.store(step.to, size, value);
            }
            O::Address => {
                let value = self.address(step.from, false);
                self.store(step.to, size, value);
            }
            O::Push => {
                let value = self.load(step.to, 4);
                self.push(value);
            }
            O::Pop => {
                let value = self.pop();
                self.store(step.to, 4, value);
            }
            O::Leave => {
                let frame = self.register(EBP);
                self.builder.def_var(self.registers[ESP as usize], frame);
                let value = self.pop();
                self.builder.def_var(self.registers[EBP as usize], value);
            }
            O::Add | O::Subtract | O::AddCarry | O::SubtractBorrow | O::Compare => {
                let carry = matches!(step.operation, O::AddCarry | O::SubtractBorrow).then(|| {
                    let flags = self.builder.use_var(self.flags);
                    self.builder.ins().band_imm_s(flags, i64::from(CARRY))
                });
                let left = self.load(step.to, size);
                let right = self.load(step.from, size);
                let value = if matches!(step.operation, O::Add | O::AddCarry) {
                    self.add(step, left, right, carry, 0)
                } else {
                    self.subtract(step, left, right, carry, 0)
                };
                if step.operation != O::Compare {
                    self.store(step.to, size, value);
                }
            }
            O::And | O::Or | O::Xor | O::Test => {
                let left = self.load(step.to, size);
                let right = self.load(step.from, size);
                let value = match step.operation {
                    O::And | O::Test => self.builder.ins().band(left, right),
                    O::Or => self.builder.ins().bor(left, right),
                    _ => self.builder.ins().bxor(left, right),
                };
                if step.operation != O::Test {
                    self.store(step.to, size, value);
                }
                if step.sets_flags {
                    self.set_flags(value, size, &[], 0);
                }
            }
            O::Increment | O::Decrement => {
                let left = self.load(step.to, size);
                let one = self.constant(1);
                let value = if step.operation == O::Increment {
                    self.add(step, left, one, None, CARRY)
                } else {
                    self.subtract(step, left, one, None, CARRY)
                };
                self.store(step.to, size, value);
            }
            O::Negate => {
                let zero = self.constant(0);
                let right = self.load(step.to, size);
                let value = self.subtract(step, zero, right, None, 0);
                self.store(step.to, size, value);
            }
            O::Not => {
                let value = self.load(step.to, size);
                let value = self.builder.ins().bnot(value);
                self.store(step.to, size, value);
            }
            O::ShiftLeft | O::ShiftRight | O::ShiftRightSigned if matches!(step.from, Place::Constant(_)) => {
                let Place::Constant(count) = step.from else { return };
                let count = i64::from(count & 31);
                if count == 0 {
                    return;
                }
                let width = i64::from(size) * 8;
                let value = self.load(step.to, size);
                let (result, carry, overflow) = if step.operation == O::ShiftLeft {
                    let wide = self.builder.ins().uextend(types::I64, value);
                    let shifted = self.builder.ins().ishl_imm_u(wide, count);
                    let result = self.builder.ins().ireduce(types::I32, shifted);
                    let carry = self.builder.ins().ushr_imm_u(shifted, width);
                    let carry = self.builder.ins().ireduce(types::I32, carry);
                    let carry = self.builder.ins().band_imm_s(carry, 1);
                    let top = self.builder.ins().ushr_imm_u(result, width - 1);
                    let differs = self.builder.ins().bxor(top, carry);
                    let differs = self.builder.ins().band_imm_s(differs, 1);
                    let over = self
                        .builder
                        .ins()
                        .ishl_imm_u(differs, i64::from(OVERFLOW.trailing_zeros()));
                    (result, carry, Some(over))
                } else {
                    let source = if step.operation == O::ShiftRight {
                        self.builder.ins().uextend(types::I64, value)
                    } else {
                        let value = self.builder.ins().ishl_imm_u(value, 32 - width);
                        let value = self.builder.ins().sshr_imm_u(value, 32 - width);
                        self.builder.ins().sextend(types::I64, value)
                    };
                    let shifted = self.builder.ins().sshr_imm_u(source, count);
                    let result = self.builder.ins().ireduce(types::I32, shifted);
                    let carry = self.builder.ins().sshr_imm_u(source, count - 1);
                    let carry = self.builder.ins().ireduce(types::I32, carry);
                    let carry = self.builder.ins().band_imm_s(carry, 1);
                    let over = (step.operation == O::ShiftRight).then(|| self.overflow_bit(value, size));
                    (result, carry, over)
                };
                self.store(step.to, size, result);
                if step.sets_flags {
                    let mut others = vec![carry];
                    others.extend(overflow);
                    self.set_flags(result, size, &others, 0);
                }
            }
            O::MultiplyLow if !step.sets_flags && size == 4 => {
                let (left, right) = if step.third == Place::None {
                    (step.to, step.from)
                } else {
                    (step.from, step.third)
                };
                let left = self.load(left, size);
                let right = self.load(right, size);
                let value = self.builder.ins().imul(left, right);
                self.store(step.to, size, value);
            }
            O::SetIf | O::MoveIf => {
                let Some(condition) = Condition::from_number(step.detail) else {
                    return self.call_interpreter(step);
                };
                let holds = self.holds(condition);
                if step.operation == O::SetIf {
                    let value = self.builder.ins().uextend(types::I32, holds);
                    self.store(step.to, 1, value);
                } else {
                    let new = self.load(step.from, size);
                    let old = self.load(step.to, size);
                    let value = self.builder.ins().select(holds, new, old);
                    self.store(step.to, size, value);
                }
            }
            O::SignExtendDouble if size == 4 => {
                let value = self.register(EAX);
                let value = self.builder.ins().sshr_imm_u(value, 31);
                self.store(Place::Register(EDX), 4, value);
            }
            O::Nothing => {}
            _ => self.call_interpreter(step),
        }
    }
}
