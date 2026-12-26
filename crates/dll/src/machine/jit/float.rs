//! x87 の読み書きと四則演算を機械語にする。スタックは `Machine` の中の値をそのまま使う。
//!
//! ここにない命令は解釈にまかせる。結果は、解釈 (`machine/float.rs`) と同じにする。

use std::mem::{offset_of, size_of};

use cranelift_codegen::ir::{
    InstBuilder, MemFlagsData, Value,
    types::{F32, F64, I8, I32, I64},
};

use super::emit::Emit;
use crate::{
    code::{Operation, Place, Step},
    machine::{
        Machine, Registers,
        float::{FloatUnit, Number},
    },
};

const NUMBER_SIZE: i64 = size_of::<Number>() as i64;

fn unit_at(field: usize) -> i32 {
    (offset_of!(Machine, registers) + offset_of!(Registers, float) + field) as i32
}

impl Emit<'_> {
    fn top(&mut self) -> Value {
        let machine = self.machine;
        let at = unit_at(offset_of!(FloatUnit, top));
        self.builder
            .ins()
            .uload8(I32, MemFlagsData::trusted(), machine, at)
    }

    fn move_top(&mut self, distance: i64) {
        let top = self.top();
        let top = self.builder.ins().iadd_imm_s(top, distance);
        let top = self.builder.ins().band_imm_s(top, 7);
        let machine = self.machine;
        let at = unit_at(offset_of!(FloatUnit, top));
        self.builder
            .ins()
            .istore8(MemFlagsData::trusted(), top, machine, at);
    }

    /// 上から `number` 番目の値の場所。
    fn slot(&mut self, number: u8) -> Value {
        let top = self.top();
        let index = self.builder.ins().iadd_imm_s(top, i64::from(number));
        let index = self.builder.ins().band_imm_s(index, 7);
        let index = self.builder.ins().uextend(I64, index);
        let offset = self.builder.ins().imul_imm_s(index, NUMBER_SIZE);
        let start = self
            .builder
            .ins()
            .iadd_imm_s(self.machine, i64::from(unit_at(offset_of!(FloatUnit, stack))));
        self.builder.ins().iadd(start, offset)
    }

    fn read_slot(&mut self, number: u8) -> Value {
        let slot = self.slot(number);
        let at = offset_of!(Number, real) as i32;
        self.builder.ins().load(F64, MemFlagsData::trusted(), slot, at)
    }

    /// 整数から読んだときの元の値は、なくなる。
    fn write_slot(&mut self, number: u8, value: Value) {
        let slot = self.slot(number);
        let flags = MemFlagsData::trusted();
        self.builder
            .ins()
            .store(flags, value, slot, offset_of!(Number, real) as i32);
        let none = self.builder.ins().iconst(I8, 0);
        self.builder
            .ins()
            .store(flags, none, slot, offset_of!(Number, has_whole) as i32);
    }

    /// スタックか、メモリーの値を倍精度で読む。80 ビットの形式は扱わない。
    fn load_real(&mut self, place: Place, size: u8) -> Value {
        match place {
            Place::Stack(number) => self.read_slot(number),
            _ => {
                let address = self.address(place, true);
                if size == 4 {
                    let value = self.read_wide(address, 4, F32);
                    self.builder.ins().fpromote(F64, value)
                } else {
                    self.read_wide(address, 8, F64)
                }
            }
        }
    }

    fn load_integer(&mut self, place: Place, size: u8) -> Value {
        let address = self.address(place, true);
        let value = self.read_memory(address, size);
        let value = if size == 2 {
            let value = self
                .builder
                .ins()
                .ireduce(cranelift_codegen::ir::types::I16, value);
            self.builder.ins().sextend(I32, value)
        } else {
            value
        };
        self.builder.ins().fcvt_from_sint(F64, value)
    }

    fn pop_values(&mut self, step: &Step) {
        if let Place::Constant(count @ 1..) = step.third {
            self.move_top(i64::from(count));
        }
    }

    /// x87 の命令でなければ、何も作らず偽を返す。
    pub fn float_step(&mut self, step: &Step) -> bool {
        use Operation as O;
        let is_stack = |place: Place| matches!(place, Place::Stack(_));
        let is_memory = |place: Place| matches!(place, Place::Memory { .. });
        let is_short = matches!(step.size, 4 | 8);
        match step.operation {
            O::FloatLoad if is_stack(step.from) || is_memory(step.from) && is_short => {
                // スタックからの複写は、整数の元の値も写すので解釈にまかせる。
                if is_stack(step.from) {
                    return false;
                }
                let value = self.load_real(step.from, step.size);
                self.move_top(-1);
                self.write_slot(0, value);
            }
            O::FloatLoadInteger if matches!(step.size, 2 | 4) => {
                let value = self.load_integer(step.from, step.size);
                self.move_top(-1);
                self.write_slot(0, value);
            }
            O::FloatStore if is_memory(step.to) && is_short => {
                let value = self.read_slot(0);
                let address = self.address(step.to, true);
                if step.size == 4 {
                    let value = self.builder.ins().fdemote(F32, value);
                    self.write_wide(address, 4, value);
                } else {
                    self.write_wide(address, 8, value);
                }
            }
            O::FloatAdd
            | O::FloatSubtract
            | O::FloatSubtractReversed
            | O::FloatMultiply
            | O::FloatDivide
            | O::FloatDivideReversed
                if is_stack(step.from) || is_short =>
            {
                let left = self.load_real(step.to, 10);
                let right = self.load_real(step.from, step.size);
                self.arithmetic_step(step, left, right);
            }
            O::FloatIntegerAdd
            | O::FloatIntegerSubtract
            | O::FloatIntegerSubtractReversed
            | O::FloatIntegerMultiply
            | O::FloatIntegerDivide
            | O::FloatIntegerDivideReversed
                if matches!(step.size, 2 | 4) =>
            {
                let left = self.load_real(step.to, 10);
                let right = self.load_integer(step.from, step.size);
                self.arithmetic_step(step, left, right);
            }
            _ => return false,
        }
        self.pop_values(step);
        true
    }

    fn arithmetic_step(&mut self, step: &Step, left: Value, right: Value) {
        use Operation as O;
        let value = match step.operation {
            O::FloatAdd | O::FloatIntegerAdd => self.builder.ins().fadd(left, right),
            O::FloatSubtract | O::FloatIntegerSubtract => self.builder.ins().fsub(left, right),
            O::FloatSubtractReversed | O::FloatIntegerSubtractReversed => {
                self.builder.ins().fsub(right, left)
            }
            O::FloatMultiply | O::FloatIntegerMultiply => self.builder.ins().fmul(left, right),
            O::FloatDivide | O::FloatIntegerDivide => self.builder.ins().fdiv(left, right),
            _ => self.builder.ins().fdiv(right, left),
        };
        if let Place::Stack(number) = step.to {
            self.write_slot(number, value);
        }
    }
}
