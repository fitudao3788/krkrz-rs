//! 128 ビットのレジスターの演算 (SSE と SSE2)。

use super::{
    Machine,
    float::{order_flags, round},
};
use crate::code::{MMX_FIRST, Operation, Place, Step};

/// 要素のバイト数に加えてある、符号がないことの印。
const UNSIGNED: u8 = 0x80;

/// 下から順に並んだ要素に分け、`change` で直してまとめる。
fn map(left: u128, right: u128, size: u8, change: impl Fn(u64, u64) -> u64) -> u128 {
    let bits = u32::from(size) * 8;
    let mask = u64::MAX >> (64 - bits);
    (0..128 / bits).fold(0, |result, index| {
        let shift = index * bits;
        let lane = |value: u128| (value >> shift) as u64 & mask;
        result | u128::from(change(lane(left), lane(right)) & mask) << shift
    })
}

/// `map` の、符号のある整数版。
fn map_signed(left: u128, right: u128, size: u8, change: impl Fn(i64, i64) -> i64) -> u128 {
    let shift = 64 - u32::from(size) * 8;
    let extend = |value: u64| (value << shift) as i64 >> shift;
    map(left, right, size, |left, right| {
        change(extend(left), extend(right)) as u64
    })
}

fn singles(value: u128) -> [f32; 4] {
    std::array::from_fn(|index| f32::from_bits((value >> (index * 32)) as u32))
}

fn doubles(value: u128) -> [f64; 2] {
    std::array::from_fn(|index| f64::from_bits((value >> (index * 64)) as u64))
}

fn longs(value: u128) -> [u32; 4] {
    std::array::from_fn(|index| (value >> (index * 32)) as u32)
}

fn from_longs(longs: [u32; 4]) -> u128 {
    longs
        .iter()
        .rev()
        .fold(0, |value, long| value << 32 | u128::from(*long))
}

fn from_doubles(doubles: [f64; 2]) -> u128 {
    u128::from(doubles[1].to_bits()) << 64 | u128::from(doubles[0].to_bits())
}

/// 下の `size` バイトだけを置き換える。
fn with_low(value: u128, new: u128, size: u8) -> u128 {
    if size == 16 {
        return new;
    }
    let mask = (1 << (u32::from(size) * 8)) - 1;
    value & !mask | new & mask
}

/// 整数にする。入りきらない値は、最も小さい整数になる。
fn to_integer(value: f64, mode: u16) -> u32 {
    let value = round(value, mode);
    if (-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        value as i32 as u32
    } else {
        0x8000_0000
    }
}

const TRUNCATE: u16 = 3;

/// レジスターの最後の 16 ビットの番号。
fn last_word(register: Place) -> u32 {
    match register {
        Place::Vector(number) if number >= MMX_FIRST => 3,
        _ => 7,
    }
}

macro_rules! calculate {
    ($operation:expr, $left:expr, $right:expr, $detail:expr, $type:ty, $bits:ty) => {{
        let (left, right): ($type, $type) = ($left, $right);
        match $operation {
            Operation::VectorAdd => left + right,
            Operation::VectorSubtract => left - right,
            Operation::VectorMultiply => left * right,
            Operation::VectorDivide => left / right,
            // 数でないものがあれば、右を返す。
            Operation::VectorMinimum => {
                if left < right {
                    left
                } else {
                    right
                }
            }
            Operation::VectorMaximum => {
                if left > right {
                    left
                } else {
                    right
                }
            }
            Operation::VectorRoot => right.sqrt(),
            Operation::VectorReciprocal => 1.0 / right,
            Operation::VectorReciprocalRoot => 1.0 / right.sqrt(),
            _ => {
                let is_true = match $detail & 3 {
                    0 => left == right,
                    1 => left < right,
                    2 => left <= right,
                    _ => left.is_nan() || right.is_nan(),
                };
                let is_true = is_true != ($detail & 4 != 0);
                <$type>::from_bits(if is_true { <$bits>::MAX } else { 0 })
            }
        }
    }};
}

impl Machine {
    #[inline]
    fn vector(&self, number: u8) -> u128 {
        self.registers.vectors[usize::from(number & 15)]
    }

    #[inline]
    fn set_vector(&mut self, place: Place, value: u128) {
        if let Place::Vector(number) = place {
            // MMX のレジスターは、下の 64 ビットだけを持つ。
            let value = if number >= MMX_FIRST {
                (value as u64).into()
            } else {
                value
            };
            self.registers.vectors[usize::from(number & 15)] = value;
        }
    }

    /// メモリーからは `size` バイトだけを読む。
    #[inline]
    fn load_vector(&self, place: Place, size: u8) -> u128 {
        match place {
            Place::Vector(number) => self.vector(number),
            Place::Memory { .. } => {
                let address = self.address(place);
                match size {
                    16 => u128::from_le_bytes(self.memory.read(address)),
                    8 => u64::from_le_bytes(self.memory.read(address)).into(),
                    _ => self.load(place, size).into(),
                }
            }
            place => self.load(place, size.min(4)).into(),
        }
    }

    fn store_vector(&mut self, place: Place, size: u8, value: u128) {
        let Place::Memory { .. } = place else {
            return self.set_vector(place, value);
        };
        let address = self.address(place);
        match size {
            16 => self.memory.write(address, value.to_le_bytes()),
            8 => self.memory.write(address, (value as u64).to_le_bytes()),
            _ => self.memory.write(address, (value as u32).to_le_bytes()),
        }
    }

    fn rounding(&self) -> u16 {
        (self.registers.vector_control >> 13 & 3) as u16
    }

    #[inline]
    fn calculate_reals(&mut self, step: &Step) {
        let left = self.load_vector(step.to, 16);
        let right = self.load_vector(step.from, step.size);
        let kind = self.load(step.third, 1);
        let value = match (step.detail, step.size) {
            (4, 4) => {
                let (left, right) = (f32::from_bits(left as u32), f32::from_bits(right as u32));
                calculate!(step.operation, left, right, kind, f32, u32)
                    .to_bits()
                    .into()
            }
            (8, 8) => {
                let (left, right) = (f64::from_bits(left as u64), f64::from_bits(right as u64));
                calculate!(step.operation, left, right, kind, f64, u64)
                    .to_bits()
                    .into()
            }
            (4, _) => {
                let (left, right) = (singles(left), singles(right));
                from_longs(std::array::from_fn(|index| {
                    calculate!(step.operation, left[index], right[index], kind, f32, u32).to_bits()
                }))
            }
            _ => {
                let (left, right) = (doubles(left), doubles(right));
                from_doubles(std::array::from_fn(|index| {
                    calculate!(step.operation, left[index], right[index], kind, f64, u64)
                }))
            }
        };
        self.set_vector(step.to, with_low(left, value, step.size));
    }

    fn convert(&mut self, step: &Step) {
        use Operation as O;
        let rounding = self.rounding();
        let to = self.load_vector(step.to, 16);
        let value = self.load_vector(step.from, step.size);
        let converted = match step.operation {
            O::IntegerToReal => {
                let value = value as u32 as i32;
                let bits = if step.detail == 4 {
                    (value as f32).to_bits().into()
                } else {
                    f64::from(value).to_bits()
                };
                with_low(to, bits.into(), step.detail)
            }
            O::RealToInteger | O::RealToIntegerTruncated => {
                let mode = if step.operation == O::RealToInteger {
                    rounding
                } else {
                    TRUNCATE
                };
                let value = if step.detail == 4 {
                    f32::from_bits(value as u32).into()
                } else {
                    f64::from_bits(value as u64)
                };
                return self.store(step.to, 4, to_integer(value, mode));
            }
            O::SingleToDouble => {
                let value = f64::from(f32::from_bits(value as u32));
                with_low(to, value.to_bits().into(), 8)
            }
            O::DoubleToSingle => {
                let value = f64::from_bits(value as u64) as f32;
                with_low(to, value.to_bits().into(), 4)
            }
            O::PackedIntegerToSingle => from_longs(longs(value).map(|value| (value as i32 as f32).to_bits())),
            O::PackedIntegerToDouble => {
                let [first, second, ..] = longs(value).map(|value| f64::from(value as i32));
                from_doubles([first, second])
            }
            O::PackedSingleToInteger => {
                from_longs(singles(value).map(|value| to_integer(value.into(), rounding)))
            }
            O::PackedSingleToIntegerTruncated => {
                from_longs(singles(value).map(|value| to_integer(value.into(), TRUNCATE)))
            }
            O::PackedDoubleToInteger | O::PackedDoubleToIntegerTruncated => {
                let is_truncated = step.operation == O::PackedDoubleToIntegerTruncated;
                let mode = if is_truncated { TRUNCATE } else { rounding };
                let [first, second] = doubles(value).map(|value| to_integer(value, mode));
                from_longs([first, second, 0, 0])
            }
            O::PackedSingleToDouble => {
                let [first, second, ..] = singles(value).map(f64::from);
                from_doubles([first, second])
            }
            _ => {
                let [first, second] = doubles(value).map(|value| (value as f32).to_bits());
                from_longs([first, second, 0, 0])
            }
        };
        self.set_vector(step.to, converted);
    }

    fn shuffle(&mut self, step: &Step) {
        use Operation as O;
        let left = self.load_vector(step.to, step.size);
        let right = self.load_vector(step.from, step.size);
        let order = self.load(step.third, 1);
        let choice = |index: u32| order >> (index * 2) & 3;
        let value = match step.operation {
            O::Shuffle32 => {
                let parts = longs(right);
                from_longs(std::array::from_fn(|index| parts[choice(index as u32) as usize]))
            }
            O::ShuffleSingles => {
                let (left, right) = (longs(left), longs(right));
                from_longs(std::array::from_fn(|index| {
                    let source = if index < 2 { left } else { right };
                    source[choice(index as u32) as usize]
                }))
            }
            O::ShuffleDoubles => {
                let (left, right) = (doubles(left), doubles(right));
                from_doubles([left[(order & 1) as usize], right[(order >> 1 & 1) as usize]])
            }
            // 半分だけを、16 ビットごとに並べ替える。
            operation => {
                let base = if operation == O::ShuffleHigh16 { 64 } else { 0 };
                let mixed = (0..4).fold(0u128, |mixed, index| {
                    let part = right >> (base + choice(index) * 16) & 0xffff;
                    mixed | part << (base + index * 16)
                });
                right & !(u128::from(u64::MAX) << base) | mixed
            }
        };
        self.set_vector(step.to, value);
    }

    fn unpack(&mut self, step: &Step) {
        let bits = u32::from(step.detail) * 8;
        let base = if step.operation == Operation::UnpackHigh {
            u32::from(step.size) * 4
        } else {
            0
        };
        let mask = (1u128 << bits) - 1;
        let left = self.load_vector(step.to, step.size) >> base;
        let right = self.load_vector(step.from, step.size) >> base;
        let value = (0..64 / bits).fold(0, |value, index| {
            let pair = left >> (index * bits) & mask | (right >> (index * bits) & mask) << bits;
            value | pair << (index * bits * 2)
        });
        self.set_vector(step.to, value);
    }

    fn pack(&mut self, step: &Step) {
        let bits = u32::from(step.detail) * 8;
        let half = bits / 2;
        let (low, high) = if step.operation == Operation::PackSigned {
            (-(1i64 << (half - 1)), (1 << (half - 1)) - 1)
        } else {
            (0, (1 << half) - 1)
        };
        let sources = [
            self.load_vector(step.to, step.size),
            self.load_vector(step.from, step.size),
        ];
        let count = u32::from(step.size) * 8 / bits;
        let mut value = 0;
        for (part, source) in (0..).zip(sources) {
            for index in 0..count {
                let shift = 64 - bits;
                let lane = ((source >> (index * bits)) as u64) << shift;
                let lane = (lane as i64 >> shift).clamp(low, high) as u128 & ((1 << half) - 1);
                value |= lane << ((part * count + index) * half);
            }
        }
        self.set_vector(step.to, value);
    }

    fn shift_lanes(&mut self, step: &Step) {
        let value = self.load_vector(step.to, step.size);
        let count = self.load_vector(step.from, step.size) as u64;
        let bits = u64::from(step.detail) * 8;
        let shifted = match step.operation {
            Operation::BytesShiftLeft => value.checked_shl(count.min(16) as u32 * 8).unwrap_or(0),
            Operation::BytesShiftRight => value.checked_shr(count.min(16) as u32 * 8).unwrap_or(0),
            Operation::LaneShiftRightSigned => {
                let count = count.min(bits - 1);
                map_signed(value, 0, step.detail, |lane, _| lane >> count)
            }
            _ if count >= bits => 0,
            Operation::LaneShiftLeft => map(value, 0, step.detail, |lane, _| lane << count),
            _ => map(value, 0, step.detail, |lane, _| lane >> count),
        };
        self.set_vector(step.to, shifted);
    }

    fn combine_lanes(&mut self, step: &Step) {
        use Operation as O;
        let left = self.load_vector(step.to, step.size);
        let right = self.load_vector(step.from, step.size);
        let size = step.detail & !UNSIGNED;
        let largest = u64::MAX >> (64 - u32::from(size) * 8);
        let limit = (largest >> 1) as i64;
        let is_unsigned = step.detail & UNSIGNED != 0;
        let all = |holds: bool| if holds { u64::MAX } else { 0 };
        let value = match step.operation {
            O::LaneAdd => map(left, right, size, u64::wrapping_add),
            O::LaneSubtract => map(left, right, size, u64::wrapping_sub),
            O::LaneAddSaturated => map_signed(left, right, size, |a, b| (a + b).clamp(-limit - 1, limit)),
            O::LaneSubtractSaturated => {
                map_signed(left, right, size, |a, b| (a - b).clamp(-limit - 1, limit))
            }
            O::LaneAddUnsignedSaturated => map(left, right, size, |a, b| (a + b).min(largest)),
            O::LaneSubtractUnsignedSaturated => map(left, right, size, u64::saturating_sub),
            O::LaneMultiplyLow => map(left, right, size, u64::wrapping_mul),
            O::LaneMultiplyHigh => map_signed(left, right, size, |a, b| (a * b) >> 16),
            O::LaneMultiplyHighUnsigned => map(left, right, size, |a, b| (a * b) >> 16),
            O::LaneMultiplyWide => map(left, right, 8, |a, b| (a & 0xffff_ffff) * (b & 0xffff_ffff)),
            O::LaneMultiplyAdd => map(left, right, 4, |a, b| {
                let part = |value: u64, shift: u32| i32::from((value >> shift) as i16);
                let sum = (part(a, 0) * part(b, 0)).wrapping_add(part(a, 16) * part(b, 16));
                sum as u32 as u64
            }),
            O::LaneEqual => map(left, right, size, |a, b| all(a == b)),
            O::LaneGreater => map_signed(left, right, size, |a, b| -i64::from(a > b)),
            O::LaneMinimum if is_unsigned => map(left, right, size, u64::min),
            O::LaneMinimum => map_signed(left, right, size, i64::min),
            O::LaneMaximum if is_unsigned => map(left, right, size, u64::max),
            O::LaneMaximum => map_signed(left, right, size, i64::max),
            O::LaneAverage => map(left, right, size, |a, b| (a + b + 1) >> 1),
            _ => map(left, right, 8, |a, b| {
                let (a, b) = (a.to_le_bytes(), b.to_le_bytes());
                a.into_iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(b))).sum()
            }),
        };
        self.set_vector(step.to, value);
    }

    /// 128 ビットのレジスターの演算でなければ、何もせず偽を返す。
    pub(super) fn run_vector(&mut self, step: &Step) -> bool {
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
                self.set_vector(step.to, with_low(to, value, size));
            }
            O::VectorLoadScalar | O::VectorSet => {
                let value = self.load_vector(step.from, size);
                self.set_vector(step.to, with_low(0, value, size));
            }
            O::VectorStoreLow => {
                let value = self.load_vector(step.from, 16);
                self.store_vector(step.to, size, value);
            }
            O::VectorGet => {
                let value = self.load_vector(step.from, 16);
                self.store(step.to, 4, value as u32);
            }
            O::VectorStoreHigh => {
                let value = self.load_vector(step.from, 16);
                self.store_vector(step.to, 8, value >> 64);
            }
            O::VectorLoadHigh | O::VectorLowToHigh => {
                let value = self.load_vector(step.from, 8) as u64;
                let to = self.load_vector(step.to, 16) as u64;
                self.set_vector(step.to, u128::from(value) << 64 | u128::from(to));
            }
            O::VectorHighToLow => {
                let value = self.load_vector(step.from, 16) >> 64;
                let to = self.load_vector(step.to, 16);
                self.set_vector(step.to, with_low(to, value, 8));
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
            | O::VectorCompareReal => self.calculate_reals(step),
            O::VectorCompareFlags => {
                let (left, right) = (self.load_vector(step.to, size), self.load_vector(step.from, size));
                let order = if size == 4 {
                    f32::from_bits(left as u32).partial_cmp(&f32::from_bits(right as u32))
                } else {
                    f64::from_bits(left as u64).partial_cmp(&f64::from_bits(right as u64))
                };
                self.set_results(order_flags(order));
            }
            O::VectorAnd | O::VectorAndNot | O::VectorOr | O::VectorXor => {
                let (left, right) = (self.load_vector(step.to, size), self.load_vector(step.from, size));
                let value = match step.operation {
                    O::VectorAnd => left & right,
                    O::VectorAndNot => !left & right,
                    O::VectorOr => left | right,
                    _ => left ^ right,
                };
                self.set_vector(step.to, value);
            }
            O::IntegerToReal
            | O::RealToInteger
            | O::RealToIntegerTruncated
            | O::SingleToDouble
            | O::DoubleToSingle
            | O::PackedIntegerToSingle
            | O::PackedIntegerToDouble
            | O::PackedSingleToInteger
            | O::PackedSingleToIntegerTruncated
            | O::PackedDoubleToInteger
            | O::PackedDoubleToIntegerTruncated
            | O::PackedSingleToDouble
            | O::PackedDoubleToSingle => self.convert(step),
            O::Shuffle32 | O::ShuffleLow16 | O::ShuffleHigh16 | O::ShuffleSingles | O::ShuffleDoubles => {
                self.shuffle(step);
            }
            O::UnpackLow | O::UnpackHigh => self.unpack(step),
            O::PackSigned | O::PackUnsigned => self.pack(step),
            O::LaneShiftLeft
            | O::LaneShiftRight
            | O::LaneShiftRightSigned
            | O::BytesShiftLeft
            | O::BytesShiftRight => self.shift_lanes(step),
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
            | O::LaneMultiplyWide
            | O::LaneEqual
            | O::LaneGreater
            | O::LaneMinimum
            | O::LaneMaximum
            | O::LaneAverage
            | O::LaneDifferences => self.combine_lanes(step),
            O::MaskBytes | O::MaskReals => {
                let value = self.load_vector(step.from, 16);
                let bits = u32::from(step.detail) * 8;
                let signs = (0..128 / bits).fold(0, |signs, index| {
                    signs | ((value >> ((index + 1) * bits - 1)) as u32 & 1) << index
                });
                self.store(step.to, 4, signs);
            }
            O::ExtractWord => {
                let place = self.load(step.third, 1) & last_word(step.from);
                let value = self.load_vector(step.from, 16) >> (place * 16);
                self.store(step.to, 4, value as u32 & 0xffff);
            }
            O::InsertWord => {
                let place = (self.load(step.third, 1) & last_word(step.to)) * 16;
                let value = u128::from(self.load(step.from, 2)) << place;
                let to = self.load_vector(step.to, 16);
                self.set_vector(step.to, to & !(0xffff << place) | value);
            }
            O::LoadVectorControl => self.registers.vector_control = self.load(step.to, 4),
            O::StoreVectorControl => {
                let control = self.registers.vector_control;
                self.store(step.to, 4, control);
            }
            _ => return false,
        }
        true
    }
}
