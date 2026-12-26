//! 鍵を計算する式を組み立てて、評価する。

use crate::parameters::{Parameters, TABLE_LENGTH};

const MAX_DEPTH: u32 = 5;
/// 原作が生成する x86 コードの上限。超えると浅い式で作り直すため、大きさも再現する。
const MAX_CODE_SIZE: u32 = 0x80;
const PROLOGUE_SIZE: u32 = 9;
const EPILOGUE_SIZE: u32 = 6;
const TABLE_MASK: u32 = TABLE_LENGTH as u32 - 1;

/// 鍵を計算する式。
#[derive(Debug)]
pub enum Expression {
    Constant(u32),
    Argument,
    Transform(Transform, Box<Expression>),
    Combine(Combine, Box<Expression>, Box<Expression>),
}

#[derive(Debug, Clone, Copy)]
pub enum Transform {
    Not,
    Negate,
    Increment,
    Decrement,
    SwapAdjacentBits,
    Xor(u32),
    Add(u32),
    Subtract(u32),
    Lookup,
}

/// 先に計算した値を `first`、後の値を `second` とする。
#[derive(Debug, Clone, Copy)]
pub enum Combine {
    Add,
    SecondMinusFirst,
    FirstMinusSecond,
    Multiply,
    ShiftLeft,
    ShiftRight,
}

impl Expression {
    pub fn generate(seed: u32, parameters: &Parameters) -> Self {
        let mut generator = Generator {
            parameters,
            random: seed,
            code_size: 0,
        };
        // 作り直すときも乱数の状態は引き継ぐ。
        (1..=MAX_DEPTH)
            .rev()
            .find_map(|depth| generator.program(depth))
            .expect("深さ 1 の式は必ず上限に収まる")
    }

    pub fn evaluate(&self, argument: u32, table: &[u32; TABLE_LENGTH]) -> u32 {
        match self {
            Self::Constant(value) => *value,
            Self::Argument => argument,
            Self::Transform(transform, input) => {
                let value = input.evaluate(argument, table);
                match *transform {
                    Transform::Not => !value,
                    Transform::Negate => value.wrapping_neg(),
                    Transform::Increment => value.wrapping_add(1),
                    Transform::Decrement => value.wrapping_sub(1),
                    Transform::SwapAdjacentBits => (value >> 1 & 0x5555_5555) | (value & 0x5555_5555) << 1,
                    Transform::Xor(operand) => value ^ operand,
                    Transform::Add(operand) => value.wrapping_add(operand),
                    Transform::Subtract(operand) => value.wrapping_sub(operand),
                    Transform::Lookup => table[(value & TABLE_MASK) as usize],
                }
            }
            Self::Combine(combine, first, second) => {
                let first = first.evaluate(argument, table);
                let second = second.evaluate(argument, table);
                match combine {
                    Combine::Add => second.wrapping_add(first),
                    Combine::SecondMinusFirst => second.wrapping_sub(first),
                    Combine::FirstMinusSecond => first.wrapping_sub(second),
                    Combine::Multiply => second.wrapping_mul(first),
                    Combine::ShiftLeft => second << (first & 0xf),
                    Combine::ShiftRight => second >> (first & 0xf),
                }
            }
        }
    }
}

struct Generator<'a> {
    parameters: &'a Parameters,
    random: u32,
    code_size: u32,
}

/// 各メソッドは、コードが上限を超えると `None` を返す。
impl Generator<'_> {
    fn program(&mut self, depth: u32) -> Option<Expression> {
        self.code_size = 0;
        self.emit(PROLOGUE_SIZE)?;
        let expression = self.combine(depth)?;
        self.emit(EPILOGUE_SIZE)?;
        Some(expression)
    }

    fn next_random(&mut self) -> u32 {
        let previous = self.random;
        self.random = previous.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        self.random ^ previous << 16 ^ previous >> 16
    }

    fn emit(&mut self, size: u32) -> Option<()> {
        self.code_size += size;
        (self.code_size <= MAX_CODE_SIZE).then_some(())
    }

    fn operand(&mut self, depth: u32) -> Option<Expression> {
        if self.next_random() & 1 != 0 {
            self.combine(depth)
        } else {
            self.transform(depth)
        }
    }

    /// 1 バイトの命令に続く即値。
    fn immediate(&mut self) -> Option<u32> {
        self.emit(1)?;
        let value = self.next_random();
        self.emit(4)?;
        Some(value)
    }

    fn combine(&mut self, depth: u32) -> Option<Expression> {
        if depth == 1 {
            return self.source();
        }
        self.emit(1)?;
        let first = self.operand(depth - 1)?;
        self.emit(2)?;
        let second = self.operand(depth - 1)?;
        let selected = self.next_random() % 6;
        let (combine, size) = match position(&self.parameters.combine_order, selected) {
            0 => (Combine::Add, 2),
            1 => (Combine::SecondMinusFirst, 2),
            2 => (Combine::FirstMinusSecond, 4),
            3 => (Combine::Multiply, 3),
            4 => (Combine::ShiftLeft, 9),
            _ => (Combine::ShiftRight, 9),
        };
        self.emit(size + 1)?;
        Some(Expression::Combine(combine, Box::new(first), Box::new(second)))
    }

    fn transform(&mut self, depth: u32) -> Option<Expression> {
        if depth == 1 {
            return self.source();
        }
        let input = self.operand(depth - 1)?;
        let selected = self.next_random() & 7;
        let (transform, size) = match position(&self.parameters.transform_order, selected) {
            0 => (Transform::Not, 2),
            1 => (Transform::Negate, 2),
            2 => (Transform::Increment, 1),
            3 => (Transform::Decrement, 1),
            4 => (Transform::SwapAdjacentBits, 21),
            5 => (Transform::Xor(self.immediate()?), 0),
            6 if self.next_random() & 1 != 0 => (Transform::Add(self.immediate()?), 0),
            6 => (Transform::Subtract(self.immediate()?), 0),
            _ => (Transform::Lookup, 13),
        };
        self.emit(size)?;
        Some(Expression::Transform(transform, Box::new(input)))
    }

    fn source(&mut self) -> Option<Expression> {
        let selected = self.next_random() % 3;
        match position(&self.parameters.source_order, selected) {
            0 => self.immediate().map(Expression::Constant),
            1 => {
                self.emit(2)?;
                Some(Expression::Argument)
            }
            _ => {
                self.emit(7)?;
                let index = self.next_random() & TABLE_MASK;
                self.emit(4)?;
                Some(Expression::Constant(self.parameters.table[index as usize]))
            }
        }
    }
}

fn position(order: &[u8], selected: u32) -> usize {
    order
        .iter()
        .position(|&value| u32::from(value) == selected)
        .expect("並び順は確認済み")
}
