//! 浮動小数点のスタック (x87)。80 ビットの代わりに、倍精度で計算する。

use super::{CARRY, Machine, PARITY, ZERO};
use crate::code::{Condition, EAX, Operation, Place, Step};

const BELOW: u16 = 0x100;
const UNORDERED: u16 = 0x400;
const EQUAL: u16 = 0x4000;
const NEGATIVE: u16 = 0x200;
const CONDITIONS: u16 = BELOW | NEGATIVE | UNORDERED | EQUAL;

// 機械語が直接読み書きするので、並びを決めておく。
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Number {
    pub(super) real: f64,
    /// 倍精度で表せない整数を読み込んだときの、元の値。64 ビットの値の転送に使われる。
    whole: i64,
    /// `whole` を使うなら 1。
    pub(super) has_whole: u8,
}

impl From<f64> for Number {
    fn from(real: f64) -> Self {
        Self {
            real,
            whole: 0,
            has_whole: 0,
        }
    }
}

#[derive(Clone, Copy)]
pub struct FloatUnit {
    pub(super) stack: [Number; 8],
    pub(super) top: u8,
    control: u16,
    status: u16,
}

impl Default for FloatUnit {
    fn default() -> Self {
        Self {
            stack: [Number::default(); 8],
            top: 0,
            control: 0x27f,
            status: 0,
        }
    }
}

impl FloatUnit {
    fn slot(&mut self, number: u8) -> &mut Number {
        &mut self.stack[usize::from(self.top.wrapping_add(number) & 7)]
    }

    pub fn push(&mut self, value: f64) {
        self.push_number(value.into());
    }

    fn push_number(&mut self, value: Number) {
        self.top = self.top.wrapping_sub(1) & 7;
        *self.slot(0) = value;
    }

    pub fn pop(&mut self) -> f64 {
        let value = self.slot(0).real;
        self.top = (self.top + 1) & 7;
        value
    }

    /// 端数の扱いの指定に従って、整数にする。
    fn round(&self, value: f64) -> f64 {
        round(value, self.control >> 10 & 3)
    }
}

/// `mode` は、0 から順に、最も近い偶数、下、上、0 の向き。
pub fn round(value: f64, mode: u16) -> f64 {
    match mode {
        0 => value.round_ties_even(),
        1 => value.floor(),
        2 => value.ceil(),
        _ => value.trunc(),
    }
}

/// 80 ビットの形式を読む。
fn from_extended(bytes: [u8; 10]) -> f64 {
    let mantissa = u64::from_le_bytes(*bytes.first_chunk().expect("8 バイトより長い"));
    let head = u16::from_le_bytes([bytes[8], bytes[9]]);
    let sign = if head & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from(head & 0x7fff);
    let value = match (exponent, mantissa) {
        (_, 0) => 0.0,
        (0x7fff, mantissa) if mantissa << 1 == 0 => f64::INFINITY,
        (0x7fff, _) => f64::NAN,
        // 2 回に分けて、途中であふれないようにする。
        _ => {
            let power = exponent - 16383 - 63;
            let half = power / 2;
            mantissa as f64 * 2f64.powi(half) * 2f64.powi(power - half)
        }
    };
    sign * value
}

fn to_extended(value: f64) -> [u8; 10] {
    let bits = value.to_bits();
    let sign = (bits >> 48 & 0x8000) as u16;
    let exponent = (bits >> 52 & 0x7ff) as u16;
    let fraction = bits & ((1 << 52) - 1);
    let (exponent, mantissa) = match (exponent, fraction) {
        (0, 0) => (0, 0),
        (0, fraction) => {
            let shift = fraction.leading_zeros();
            ((16383 - 1022 + 11 - shift as i32) as u16, fraction << shift)
        }
        (0x7ff, fraction) => (0x7fff, 1 << 63 | fraction << 11),
        (exponent, fraction) => (exponent + 16383 - 1023, 1 << 63 | fraction << 11),
    };
    let mut bytes = [0; 10];
    bytes[..8].copy_from_slice(&u64::to_le_bytes(mantissa));
    bytes[8..].copy_from_slice(&(sign | exponent).to_le_bytes());
    bytes
}

/// 32 ビットの形式の、演算の環境の大きさ。
const ENVIRONMENT_SIZE: u32 = 28;

impl Machine {
    /// 制御、状態、使用状況を書く。命令の場所は残さないので 0。
    fn store_environment(&mut self, address: u32) {
        let float = &self.registers.float;
        let status = float.status & !0x3800 | u16::from(float.top) << 11;
        let fields = [float.control, status, 0xffff];
        for index in 0..7 {
            let value = fields.get(index as usize).copied().unwrap_or(0);
            self.memory.set_long(address + index * 4, value.into());
        }
    }

    fn load_environment(&mut self, address: u32) {
        let [control, status] = [0, 4].map(|at| self.memory.word(address + at));
        let float = &mut self.registers.float;
        float.control = control;
        float.status = status;
        float.top = (status >> 11 & 7) as u8;
    }

    pub fn set_real_result(&mut self, value: f64) {
        self.registers.float.push(value);
    }

    fn float_value(&mut self, place: Place, size: u8) -> f64 {
        match place {
            Place::Stack(number) => self.registers.float.slot(number).real,
            Place::Memory { .. } => {
                let address = self.address(place);
                match size {
                    4 => f32::from_le_bytes(self.memory.read(address)).into(),
                    8 => f64::from_le_bytes(self.memory.read(address)),
                    _ => from_extended(self.memory.read(address)),
                }
            }
            _ => 0.0,
        }
    }

    fn integer_value(&self, place: Place, size: u8) -> i64 {
        let address = self.address(place);
        match size {
            2 => i16::from_le_bytes(self.memory.read(address)).into(),
            4 => i32::from_le_bytes(self.memory.read(address)).into(),
            _ => i64::from_le_bytes(self.memory.read(address)),
        }
    }

    fn store_integer(&mut self, step: &Step) {
        let number = *self.registers.float.slot(0);
        let value = if step.operation == Operation::FloatStoreTruncated {
            number.real.trunc()
        } else {
            self.registers.float.round(number.real)
        };
        // 入りきらない値は、最も小さい整数になる。
        let within = |low: f64| value >= low && value < -low;
        let address = self.address(step.to);
        match step.size {
            2 => {
                let value = if within(-32768.0) { value as i16 } else { i16::MIN };
                self.memory.write(address, value.to_le_bytes());
            }
            4 => {
                let value = if within(-2_147_483_648.0) {
                    value as i32
                } else {
                    i32::MIN
                };
                self.memory.write(address, value.to_le_bytes());
            }
            _ => {
                let whole = (number.has_whole != 0).then_some(number.whole);
                let value = if within(-(2f64.powi(63))) {
                    value as i64
                } else {
                    i64::MIN
                };
                self.memory.write(address, whole.unwrap_or(value).to_le_bytes());
            }
        }
    }

    fn compare_float(&mut self, step: &Step) {
        let left = self.registers.float.slot(0).real;
        let right = if step.detail == 1 {
            self.integer_value(step.from, step.size) as f64
        } else {
            self.float_value(step.from, step.size)
        };
        let order = left.partial_cmp(&right);
        if step.operation == Operation::FloatCompareFlags {
            self.set_results(order_flags(order));
            return;
        }
        let status = match order {
            None => BELOW | UNORDERED | EQUAL,
            Some(std::cmp::Ordering::Less) => BELOW,
            Some(std::cmp::Ordering::Equal) => EQUAL,
            Some(std::cmp::Ordering::Greater) => 0,
        };
        let float = &mut self.registers.float;
        float.status = float.status & !CONDITIONS | status;
    }

    fn load_float(&mut self, step: &Step) {
        let number = match step.operation {
            Operation::FloatLoad => match step.from {
                Place::Stack(number) => *self.registers.float.slot(number),
                place => self.float_value(place, step.size).into(),
            },
            Operation::FloatLoadInteger => {
                let value = self.integer_value(step.from, step.size);
                let is_inexact = value as f64 as i64 != value || value == i64::MAX;
                Number {
                    real: value as f64,
                    whole: value,
                    has_whole: is_inexact.into(),
                }
            }
            _ => {
                use std::f64::consts;
                let constants = [
                    1.0,
                    consts::LOG2_10,
                    consts::LOG2_E,
                    consts::PI,
                    consts::LOG10_2,
                    consts::LN_2,
                    0.0,
                ];
                constants
                    .get(usize::from(step.detail))
                    .copied()
                    .unwrap_or(0.0)
                    .into()
            }
        };
        self.registers.float.push_number(number);
    }

    fn arithmetic(&mut self, step: &Step) {
        use Operation as O;
        let left = self.float_value(step.to, 10);
        let is_integer = matches!(
            step.operation,
            O::FloatIntegerAdd
                | O::FloatIntegerSubtract
                | O::FloatIntegerSubtractReversed
                | O::FloatIntegerMultiply
                | O::FloatIntegerDivide
                | O::FloatIntegerDivideReversed
        );
        let right = if is_integer {
            self.integer_value(step.from, step.size) as f64
        } else {
            self.float_value(step.from, step.size)
        };
        let value = match step.operation {
            O::FloatAdd | O::FloatIntegerAdd => left + right,
            O::FloatSubtract | O::FloatIntegerSubtract => left - right,
            O::FloatSubtractReversed | O::FloatIntegerSubtractReversed => right - left,
            O::FloatMultiply | O::FloatIntegerMultiply => left * right,
            O::FloatDivide | O::FloatIntegerDivide => left / right,
            _ => right / left,
        };
        if let Place::Stack(number) = step.to {
            *self.registers.float.slot(number) = value.into();
        }
    }

    /// 上の 1 つか 2 つの値だけを使う計算。
    fn calculate(&mut self, operation: Operation) {
        use Operation as O;
        let float = &mut self.registers.float;
        let (first, second) = (float.slot(0).real, float.slot(1).real);
        // 2 つを使う計算は、1 つを取り出して、残りに答えを入れる。
        let mut replace_both = |value: f64| {
            float.pop();
            *float.slot(0) = value.into();
        };
        let value = match operation {
            O::FloatArcTangent => return replace_both(second.atan2(first)),
            O::FloatLogarithm => return replace_both(second * first.log2()),
            O::FloatLogarithmPlusOne => {
                return replace_both(second * first.ln_1p() * std::f64::consts::LOG2_E);
            }
            O::FloatNegate => -first,
            O::FloatAbsolute => first.abs(),
            O::FloatRoot => first.sqrt(),
            O::FloatRound => float.round(first),
            O::FloatSine => first.sin(),
            O::FloatCosine | O::FloatSineCosine => first.cos(),
            O::FloatPower => (first * std::f64::consts::LN_2).exp_m1(),
            O::FloatScale => first * second.trunc().clamp(-2200.0, 2200.0).exp2(),
            O::FloatRemainder => first % second,
            O::FloatRemainderNearest => first - second * (first / second).round_ties_even(),
            O::FloatTangent => first.tan(),
            _ => first.abs().log2().floor(),
        };
        float.status &= !CONDITIONS;
        let is_split = matches!(operation, O::FloatSineCosine | O::FloatTangent | O::FloatExtract);
        *float.slot(0) = match operation {
            O::FloatSineCosine => first.sin().into(),
            _ => value.into(),
        };
        if is_split {
            float.push(match operation {
                O::FloatSineCosine => value,
                O::FloatTangent => 1.0,
                _ => first / value.exp2(),
            });
        }
    }

    pub(super) fn run_float(&mut self, step: &Step) {
        use Operation as O;
        match step.operation {
            O::FloatLoad | O::FloatLoadInteger | O::FloatLoadConstant => self.load_float(step),
            O::FloatStore => {
                let number = *self.registers.float.slot(0);
                match step.to {
                    Place::Stack(place) => *self.registers.float.slot(place) = number,
                    place => {
                        let address = self.address(place);
                        match step.size {
                            4 => self.memory.write(address, (number.real as f32).to_le_bytes()),
                            8 => self.memory.write(address, number.real.to_le_bytes()),
                            _ => self.memory.write(address, to_extended(number.real)),
                        }
                    }
                }
            }
            O::FloatStoreInteger | O::FloatStoreTruncated => self.store_integer(step),
            O::FloatExchange => {
                if let Place::Stack(other) = step.from {
                    let top = *self.registers.float.slot(0);
                    let value = std::mem::replace(self.registers.float.slot(other), top);
                    *self.registers.float.slot(0) = value;
                }
            }
            O::FloatCompare | O::FloatCompareFlags => self.compare_float(step),
            O::FloatExamine => {
                let value = self.registers.float.slot(0).real;
                let kind = if value.is_nan() {
                    BELOW
                } else if value.is_infinite() {
                    BELOW | UNORDERED
                } else if value == 0.0 {
                    EQUAL
                } else {
                    UNORDERED
                };
                let sign = if value.is_sign_negative() { NEGATIVE } else { 0 };
                let float = &mut self.registers.float;
                float.status = float.status & !CONDITIONS | kind | sign;
            }
            O::FloatFree => {}
            O::FloatInitialize => self.registers.float = FloatUnit::default(),
            O::FloatIncrement => self.registers.float.top = (self.registers.float.top + 1) & 7,
            O::FloatDecrement => self.registers.float.top = self.registers.float.top.wrapping_sub(1) & 7,
            O::FloatLoadControl => self.registers.float.control = self.load(step.from, 2) as u16,
            O::FloatStoreControl => {
                let control = self.registers.float.control;
                self.store(step.to, 2, control.into());
            }
            O::FloatStoreEnvironment => {
                let address = self.address(step.to);
                self.store_environment(address);
            }
            O::FloatLoadEnvironment => {
                let address = self.address(step.from);
                self.load_environment(address);
            }
            O::FloatSave => {
                let address = self.address(step.to);
                self.store_environment(address);
                for number in 0..8 {
                    let value = to_extended(self.registers.float.slot(number).real);
                    self.memory
                        .write(address + ENVIRONMENT_SIZE + u32::from(number) * 10, value);
                }
                self.registers.float = FloatUnit::default();
            }
            O::FloatRestore => {
                let address = self.address(step.from);
                self.load_environment(address);
                for number in 0..8 {
                    let at = address + ENVIRONMENT_SIZE + u32::from(number) * 10;
                    let value = from_extended(self.memory.read(at));
                    *self.registers.float.slot(number) = value.into();
                }
            }
            O::FloatStoreStatus => {
                let float = &self.registers.float;
                let status = float.status & !0x3800 | u16::from(float.top) << 11;
                let place = if step.to == Place::None {
                    Place::Register(EAX)
                } else {
                    step.to
                };
                self.store(place, 2, status.into());
            }
            O::FloatMoveIf => {
                let condition = Condition::from_number(step.detail);
                if condition.is_some_and(|condition| self.holds(condition))
                    && let Place::Stack(number) = step.from
                {
                    let value = *self.registers.float.slot(number);
                    *self.registers.float.slot(0) = value;
                }
            }
            O::FloatAdd
            | O::FloatSubtract
            | O::FloatSubtractReversed
            | O::FloatMultiply
            | O::FloatDivide
            | O::FloatDivideReversed
            | O::FloatIntegerAdd
            | O::FloatIntegerSubtract
            | O::FloatIntegerSubtractReversed
            | O::FloatIntegerMultiply
            | O::FloatIntegerDivide
            | O::FloatIntegerDivideReversed => self.arithmetic(step),
            operation => self.calculate(operation),
        }
        if let Place::Constant(count) = step.third {
            for _ in 0..count {
                self.registers.float.pop();
            }
        }
    }
}

/// 小数を比べた結果を、状態で表したもの。
pub fn order_flags(order: Option<std::cmp::Ordering>) -> u32 {
    match order {
        None => ZERO | PARITY | CARRY,
        Some(std::cmp::Ordering::Less) => CARRY,
        Some(std::cmp::Ordering::Equal) => ZERO,
        Some(std::cmp::Ordering::Greater) => 0,
    }
}
