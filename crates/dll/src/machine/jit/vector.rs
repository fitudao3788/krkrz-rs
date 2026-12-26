//! MMX と SSE の命令を機械語にする。レジスターは `Machine` の中の値をそのまま使う。
//!
//! ここにない命令は解釈にまかせる。結果は、解釈 (`machine/vector.rs`) と同じにする。

use std::mem::offset_of;

use cranelift_codegen::ir::{
    ConstantData, Endianness, InstBuilder, MemFlagsData, Type, Value,
    condcodes::{FloatCC, IntCC},
    types::{F32, F32X4, F64, F64X2, I8X16, I16X8, I32X4, I64, I64X2},
};

use super::emit::Emit;
use crate::{
    code::{MMX_FIRST, Operation, Place, Step},
    machine::{Machine, Registers},
};

fn register_at(number: u8) -> i32 {
    (offset_of!(Machine, registers) + offset_of!(Registers, vectors) + usize::from(number & 15) * 16) as i32
}

/// 要素のバイト数と、浮動小数点かどうかで決まる型。
fn integer_type(lane: u8) -> Option<Type> {
    match lane {
        1 => Some(I8X16),
        2 => Some(I16X8),
        4 => Some(I32X4),
        8 => Some(I64X2),
        _ => None,
    }
}

impl Emit<'_> {
    pub fn cast(&mut self, ty: Type, value: Value) -> Value {
        if self.builder.func.dfg.value_type(value) == ty {
            return value;
        }
        let flags = MemFlagsData::new().with_endianness(Endianness::Little);
        self.builder.ins().bitcast(ty, flags, value)
    }

    fn bytes_constant(&mut self, bytes: [u8; 16]) -> Value {
        let data = ConstantData::from(&bytes[..]);
        let constant = self.builder.func.dfg.constants.insert(data);
        self.builder.ins().vconst(I8X16, constant)
    }

    /// 2 つの値の 32 バイトから、`from` の順に 16 バイトを選ぶ。
    fn pick(&mut self, left: Value, right: Value, from: [u8; 16]) -> Value {
        let (left, right) = (self.cast(I8X16, left), self.cast(I8X16, right));
        let mask = self
            .builder
            .func
            .dfg
            .immediates
            .push(ConstantData::from(&from[..]));
        self.builder.ins().shuffle(left, right, mask)
    }

    /// レジスターか、メモリーの `size` バイトを、上を 0 にした 128 ビットで読む。
    fn load_vector(&mut self, place: Place, size: u8) -> Value {
        match place {
            Place::Vector(number) => {
                let (machine, at) = (self.machine, register_at(number));
                self.builder
                    .ins()
                    .load(I8X16, MemFlagsData::trusted(), machine, at)
            }
            Place::Memory { .. } if size == 16 => {
                let address = self.address(place, true);
                self.read_wide(address, 16, I8X16)
            }
            Place::Memory { .. } if size == 8 => {
                let address = self.address(place, true);
                let value = self.read_wide(address, 8, I64);
                let value = self.builder.ins().scalar_to_vector(I64X2, value);
                self.cast(I8X16, value)
            }
            _ => {
                let value = self.load(place, size.min(4));
                let value = self.builder.ins().scalar_to_vector(I32X4, value);
                self.cast(I8X16, value)
            }
        }
    }

    fn set_vector(&mut self, place: Place, value: Value) {
        let Place::Vector(number) = place else {
            return;
        };
        let mut value = self.cast(I8X16, value);
        // MMX のレジスターは、下の 64 ビットだけを持つ。
        if number >= MMX_FIRST {
            let mask = self.bytes_constant(std::array::from_fn(|index| if index < 8 { 0xff } else { 0 }));
            value = self.builder.ins().band(value, mask);
        }
        let (machine, at) = (self.machine, register_at(number));
        self.builder
            .ins()
            .store(MemFlagsData::trusted(), value, machine, at);
    }

    fn store_vector(&mut self, place: Place, size: u8, value: Value) {
        let Place::Memory { .. } = place else {
            return self.set_vector(place, value);
        };
        let address = self.address(place, true);
        match size {
            16 => self.write_wide(address, 16, value),
            8 => {
                let value = self.cast(I64X2, value);
                let value = self.builder.ins().extractlane(value, 0u8);
                self.write_wide(address, 8, value);
            }
            _ => {
                let value = self.cast(I32X4, value);
                let value = self.builder.ins().extractlane(value, 0u8);
                self.write_memory(address, 4, value);
            }
        }
    }

    /// 下の `size` バイトだけを `new` に置き換える。
    fn with_low(&mut self, value: Value, new: Value, size: u8) -> Value {
        let from = std::array::from_fn(|index| {
            let index = index as u8;
            if index < size { 16 + index } else { index }
        });
        self.pick(value, new, from)
    }

    /// MMX と SSE の命令でなければ、何も作らず偽を返す。
    pub fn vector_step(&mut self, step: &Step) -> bool {
        use Operation as O;
        let size = step.size;
        match step.operation {
            O::VectorMove if size == 16 => {
                let value = self.load_vector(step.from, 16);
                self.store_vector(step.to, 16, value);
            }
            O::VectorMove => {
                let value = self.load_vector(step.from, size);
                let to = self.load_vector(step.to, 16);
                let value = self.with_low(to, value, size);
                self.set_vector(step.to, value);
            }
            O::VectorLoadScalar | O::VectorSet => {
                let value = self.load_vector(step.from, size);
                let zero = self.bytes_constant([0; 16]);
                let value = self.with_low(zero, value, size);
                self.set_vector(step.to, value);
            }
            O::VectorStoreLow => {
                let value = self.load_vector(step.from, 16);
                self.store_vector(step.to, size, value);
            }
            O::VectorGet => {
                let value = self.load_vector(step.from, 16);
                let value = self.cast(I32X4, value);
                let value = self.builder.ins().extractlane(value, 0u8);
                self.store(step.to, 4, value);
            }
            O::VectorStoreHigh => {
                let value = self.load_vector(step.from, 16);
                let value = self.pick(value, value, std::array::from_fn(|index| 8 + (index as u8 & 7)));
                self.store_vector(step.to, 8, value);
            }
            O::VectorLoadHigh | O::VectorLowToHigh => {
                let value = self.load_vector(step.from, 8);
                let to = self.load_vector(step.to, 16);
                let from = std::array::from_fn(|index| {
                    let index = index as u8;
                    if index < 8 { index } else { 16 + index - 8 }
                });
                let value = self.pick(to, value, from);
                self.set_vector(step.to, value);
            }
            O::VectorHighToLow => {
                let value = self.load_vector(step.from, 16);
                let to = self.load_vector(step.to, 16);
                let from = std::array::from_fn(|index| {
                    let index = index as u8;
                    if index < 8 { 16 + 8 + index } else { index }
                });
                let value = self.pick(to, value, from);
                self.set_vector(step.to, value);
            }
            O::VectorAnd | O::VectorAndNot | O::VectorOr | O::VectorXor => {
                let left = self.load_vector(step.to, size);
                let right = self.load_vector(step.from, size);
                let value = match step.operation {
                    O::VectorAnd => self.builder.ins().band(left, right),
                    O::VectorAndNot => self.builder.ins().band_not(right, left),
                    O::VectorOr => self.builder.ins().bor(left, right),
                    _ => self.builder.ins().bxor(left, right),
                };
                self.set_vector(step.to, value);
            }
            O::VectorAdd
            | O::VectorSubtract
            | O::VectorMultiply
            | O::VectorDivide
            | O::VectorMinimum
            | O::VectorMaximum
            | O::VectorRoot
            | O::VectorReciprocal
            | O::VectorReciprocalRoot
            | O::VectorCompareReal => return self.real_step(step),
            O::IntegerToReal | O::SingleToDouble | O::DoubleToSingle | O::PackedIntegerToSingle => {
                self.convert_step(step);
            }
            O::Shuffle32 | O::ShuffleLow16 | O::ShuffleHigh16 | O::ShuffleSingles | O::ShuffleDoubles => {
                return self.shuffle_step(step);
            }
            O::UnpackLow | O::UnpackHigh => self.unpack_step(step),
            O::PackSigned | O::PackUnsigned => return self.pack_step(step),
            O::LaneShiftLeft
            | O::LaneShiftRight
            | O::LaneShiftRightSigned
            | O::BytesShiftLeft
            | O::BytesShiftRight => return self.shift_step(step),
            O::LaneAdd
            | O::LaneSubtract
            | O::LaneAddSaturated
            | O::LaneAddUnsignedSaturated
            | O::LaneSubtractSaturated
            | O::LaneSubtractUnsignedSaturated
            | O::LaneMultiplyLow
            | O::LaneMultiplyHigh
            | O::LaneMultiplyHighUnsigned
            | O::LaneMultiplyAdd
            | O::LaneEqual
            | O::LaneGreater
            | O::LaneMinimum
            | O::LaneMaximum
            | O::LaneAverage => return self.lane_step(step),
            _ => return false,
        }
        true
    }

    fn lane_step(&mut self, step: &Step) -> bool {
        use Operation as O;
        /// `detail` に加えてある、符号がないことの印。
        const UNSIGNED: u8 = 0x80;
        let lane = step.detail & !UNSIGNED;
        let is_unsigned = step.detail & UNSIGNED != 0;
        let is_supported = match step.operation {
            O::LaneAdd | O::LaneSubtract | O::LaneEqual | O::LaneGreater => matches!(lane, 1 | 2 | 4),
            O::LaneAddSaturated
            | O::LaneAddUnsignedSaturated
            | O::LaneSubtractSaturated
            | O::LaneSubtractUnsignedSaturated
            | O::LaneAverage => matches!(lane, 1 | 2),
            O::LaneMultiplyLow => matches!(lane, 2 | 4),
            O::LaneMultiplyHigh | O::LaneMultiplyHighUnsigned | O::LaneMultiplyAdd => true,
            _ => matches!(lane, 1 | 2 | 4),
        };
        let ty = match step.operation {
            O::LaneMultiplyHigh | O::LaneMultiplyHighUnsigned | O::LaneMultiplyAdd => Some(I16X8),
            _ => integer_type(lane),
        };
        let Some(ty) = ty.filter(|_| is_supported) else {
            return false;
        };
        let left = self.load_vector(step.to, step.size);
        let right = self.load_vector(step.from, step.size);
        let (a, b) = (self.cast(ty, left), self.cast(ty, right));
        let value = match step.operation {
            O::LaneAdd => self.builder.ins().iadd(a, b),
            O::LaneSubtract => self.builder.ins().isub(a, b),
            O::LaneAddSaturated => self.builder.ins().sadd_sat(a, b),
            O::LaneSubtractSaturated => self.builder.ins().ssub_sat(a, b),
            O::LaneAddUnsignedSaturated => self.builder.ins().uadd_sat(a, b),
            O::LaneSubtractUnsignedSaturated => self.builder.ins().usub_sat(a, b),
            O::LaneMultiplyLow => self.builder.ins().imul(a, b),
            O::LaneEqual => self.builder.ins().icmp(IntCC::Equal, a, b),
            O::LaneGreater => self.builder.ins().icmp(IntCC::SignedGreaterThan, a, b),
            O::LaneMinimum if is_unsigned => self.builder.ins().umin(a, b),
            O::LaneMinimum => self.builder.ins().smin(a, b),
            O::LaneMaximum if is_unsigned => self.builder.ins().umax(a, b),
            O::LaneMaximum => self.builder.ins().smax(a, b),
            O::LaneAverage => self.builder.ins().avg_round(a, b),
            O::LaneMultiplyAdd => {
                let (low_a, low_b) = (self.builder.ins().swiden_low(a), self.builder.ins().swiden_low(b));
                let low = self.builder.ins().imul(low_a, low_b);
                let (high_a, high_b) = (
                    self.builder.ins().swiden_high(a),
                    self.builder.ins().swiden_high(b),
                );
                let high = self.builder.ins().imul(high_a, high_b);
                self.builder.ins().iadd_pairwise(low, high)
            }
            operation => {
                // 倍の幅で掛けて、上の半分を取る。
                let is_signed = operation == O::LaneMultiplyHigh;
                let [low, high] = [false, true].map(|is_high| {
                    let [a, b] = [a, b].map(|value| match (is_signed, is_high) {
                        (true, false) => self.builder.ins().swiden_low(value),
                        (true, true) => self.builder.ins().swiden_high(value),
                        (false, false) => self.builder.ins().uwiden_low(value),
                        (false, true) => self.builder.ins().uwiden_high(value),
                    });
                    let product = self.builder.ins().imul(a, b);
                    self.builder.ins().ushr_imm_u(product, 16)
                });
                // 16 ビットずつの下の半分を、順に並べる。
                let from = std::array::from_fn(|index| {
                    let index = index as u8;
                    let (word, byte) = (index / 2, index % 2);
                    word / 4 * 16 + word % 4 * 4 + byte
                });
                self.pick(low, high, from)
            }
        };
        self.set_vector(step.to, value);
        true
    }

    fn shift_step(&mut self, step: &Step) -> bool {
        use Operation as O;
        // 数がレジスターで決まるものは、解釈にまかせる。
        let Place::Constant(count) = step.from else {
            return false;
        };
        let count = count & 0xff;
        let bits = u32::from(step.detail) * 8;
        let is_bytes = matches!(step.operation, O::BytesShiftLeft | O::BytesShiftRight);
        if !is_bytes && !matches!(step.detail, 2 | 4 | 8) {
            return false;
        }
        let value = self.load_vector(step.to, step.size);
        let zero = self.bytes_constant([0; 16]);
        let shifted = if is_bytes {
            let count = count.min(16) as u8;
            let is_left = step.operation == O::BytesShiftLeft;
            let from = std::array::from_fn(|index| {
                let index = index as u8;
                match is_left {
                    true if index < count => 16,
                    true => index - count,
                    false if index + count < 16 => index + count,
                    false => 16,
                }
            });
            self.pick(value, zero, from)
        } else if count >= bits && step.operation != O::LaneShiftRightSigned {
            zero
        } else {
            let ty = integer_type(step.detail).expect("要素の大きさは調べてある");
            let value = self.cast(ty, value);
            let count = i64::from(count.min(bits - 1));
            match step.operation {
                O::LaneShiftLeft => self.builder.ins().ishl_imm_u(value, count),
                O::LaneShiftRight => self.builder.ins().ushr_imm_u(value, count),
                _ => self.builder.ins().sshr_imm_u(value, count),
            }
        };
        self.set_vector(step.to, shifted);
        true
    }

    fn unpack_step(&mut self, step: &Step) {
        let lane = step.detail;
        let base = if step.operation == Operation::UnpackHigh {
            step.size / 2
        } else {
            0
        };
        let left = self.load_vector(step.to, step.size);
        let right = self.load_vector(step.from, step.size);
        // 左右の要素を、交互に並べる。
        let from = std::array::from_fn(|index| {
            let index = index as u8;
            let (element, byte) = (index / lane, index % lane);
            (element % 2) * 16 + base + element / 2 * lane + byte
        });
        let value = self.pick(left, right, from);
        self.set_vector(step.to, value);
    }

    fn pack_step(&mut self, step: &Step) -> bool {
        let ty = match step.detail {
            2 => I16X8,
            4 => I32X4,
            _ => return false,
        };
        let mut left = self.load_vector(step.to, step.size);
        let mut right = self.load_vector(step.from, step.size);
        // MMX では、2 つの下の半分をつないでから縮める。
        if step.size == 8 {
            let from = std::array::from_fn(|index| {
                let index = index as u8;
                if index < 8 { index } else { 16 + index - 8 }
            });
            left = self.pick(left, right, from);
            right = left;
        }
        let (left, right) = (self.cast(ty, left), self.cast(ty, right));
        let value = if step.operation == Operation::PackSigned {
            self.builder.ins().snarrow(left, right)
        } else {
            self.builder.ins().unarrow(left, right)
        };
        self.set_vector(step.to, value);
        true
    }

    fn shuffle_step(&mut self, step: &Step) -> bool {
        use Operation as O;
        let Place::Constant(order) = step.third else {
            return false;
        };
        let order = order as u8;
        let choice = |index: u8| order >> (index * 2) & 3;
        let left = self.load_vector(step.to, step.size);
        let right = self.load_vector(step.from, step.size);
        let from: [u8; 16] = std::array::from_fn(|index| {
            let index = index as u8;
            match step.operation {
                O::Shuffle32 => 16 + choice(index / 4) * 4 + index % 4,
                O::ShuffleSingles => {
                    let source = if index < 8 { 0 } else { 16 };
                    source + choice(index / 4) * 4 + index % 4
                }
                O::ShuffleDoubles => {
                    let number = index / 8;
                    number * 16 + (order >> number & 1) * 8 + index % 8
                }
                operation => {
                    let base = if operation == O::ShuffleHigh16 { 8 } else { 0 };
                    if index >= base && index < base + 8 {
                        let word = (index - base) / 2;
                        16 + base + choice(word) * 2 + index % 2
                    } else {
                        16 + index
                    }
                }
            }
        });
        let value = self.pick(left, right, from);
        self.set_vector(step.to, value);
        true
    }

    fn convert_step(&mut self, step: &Step) {
        use Operation as O;
        let to = self.load_vector(step.to, 16);
        let value = self.load_vector(step.from, step.size);
        let converted = match step.operation {
            O::IntegerToReal => {
                let value = self.cast(I32X4, value);
                let value = self.builder.ins().extractlane(value, 0u8);
                let ty = if step.detail == 4 { F32 } else { F64 };
                let value = self.builder.ins().fcvt_from_sint(ty, value);
                self.insert_real(to, value)
            }
            O::SingleToDouble => {
                let value = self.real_at_zero(value, F32);
                let value = self.builder.ins().fpromote(F64, value);
                self.insert_real(to, value)
            }
            O::DoubleToSingle => {
                let value = self.real_at_zero(value, F64);
                let value = self.builder.ins().fdemote(F32, value);
                self.insert_real(to, value)
            }
            _ => {
                let value = self.cast(I32X4, value);
                self.builder.ins().fcvt_from_sint(F32X4, value)
            }
        };
        self.set_vector(step.to, converted);
    }

    fn real_at_zero(&mut self, value: Value, ty: Type) -> Value {
        let vector = if ty == F32 { F32X4 } else { F64X2 };
        let value = self.cast(vector, value);
        self.builder.ins().extractlane(value, 0u8)
    }

    /// 一番下の要素を置き換える。
    fn insert_real(&mut self, vector: Value, value: Value) -> Value {
        let ty = if self.builder.func.dfg.value_type(value) == F32 {
            F32X4
        } else {
            F64X2
        };
        let vector = self.cast(ty, vector);
        self.builder.ins().insertlane(vector, value, 0u8)
    }

    fn real_step(&mut self, step: &Step) -> bool {
        let Place::Constant(kind) = (match step.operation {
            Operation::VectorCompareReal => step.third,
            _ => Place::Constant(0),
        }) else {
            return false;
        };
        let (ty, is_scalar) = match (step.detail, step.size) {
            (4, 4) => (F32X4, true),
            (8, 8) => (F64X2, true),
            (4, _) => (F32X4, false),
            (8, _) => (F64X2, false),
            _ => return false,
        };
        let original = self.load_vector(step.to, 16);
        let right = self.load_vector(step.from, step.size);
        let (a, b) = (self.cast(ty, original), self.cast(ty, right));
        let value = self.real_operation(step.operation, ty, a, b, kind);
        // 1 つだけを計算する命令は、ほかの要素を変えない。
        let value = if is_scalar {
            let value = self.cast(I8X16, value);
            self.with_low(original, value, step.size)
        } else {
            value
        };
        self.set_vector(step.to, value);
        true
    }

    fn real_operation(&mut self, operation: Operation, ty: Type, a: Value, b: Value, kind: u32) -> Value {
        use Operation as O;
        let one = |emit: &mut Self| {
            let value = if ty == F32X4 {
                emit.builder.ins().f32const(1.0)
            } else {
                emit.builder.ins().f64const(1.0)
            };
            emit.builder.ins().splat(ty, value)
        };
        match operation {
            O::VectorAdd => self.builder.ins().fadd(a, b),
            O::VectorSubtract => self.builder.ins().fsub(a, b),
            O::VectorMultiply => self.builder.ins().fmul(a, b),
            O::VectorDivide => self.builder.ins().fdiv(a, b),
            // 数でないものがあれば、右を返す。
            O::VectorMinimum | O::VectorMaximum => {
                let condition = if operation == O::VectorMinimum {
                    FloatCC::LessThan
                } else {
                    FloatCC::GreaterThan
                };
                let is_left = self.builder.ins().fcmp(condition, a, b);
                let is_left = self.cast(ty, is_left);
                self.builder.ins().bitselect(is_left, a, b)
            }
            O::VectorRoot => self.builder.ins().sqrt(b),
            O::VectorReciprocal => {
                let one = one(self);
                self.builder.ins().fdiv(one, b)
            }
            O::VectorReciprocalRoot => {
                let one = one(self);
                let root = self.builder.ins().sqrt(b);
                self.builder.ins().fdiv(one, root)
            }
            _ => {
                let condition = [
                    FloatCC::Equal,
                    FloatCC::LessThan,
                    FloatCC::LessThanOrEqual,
                    FloatCC::Unordered,
                ][(kind & 3) as usize];
                let mut holds = self.builder.ins().fcmp(condition, a, b);
                if kind & 4 != 0 {
                    holds = self.builder.ins().bnot(holds);
                }
                self.cast(ty, holds)
            }
        }
    }
}
