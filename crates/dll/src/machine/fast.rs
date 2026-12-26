//! よく使う命令を、値の場所と大きさごとに専用の関数にして、実行のたびの判別を省く。

use super::{
    CARRY, Machine,
    integer::{add, subtract, value_flags},
};
use crate::code::{Operation, Place, Step};

pub type Handler = fn(&mut Machine, &Step);

// 値の場所。
const REGISTER: u8 = 0;
const CONSTANT: u8 = 1;
const MEMORY: u8 = 2;

// 演算。
const MOVE: u8 = 0;
const ADD: u8 = 1;
const SUBTRACT: u8 = 2;
const COMPARE: u8 = 3;
const AND: u8 = 4;
const TEST: u8 = 5;
const OR: u8 = 6;
const XOR: u8 = 7;
const INCREMENT: u8 = 8;
const DECREMENT: u8 = 9;

fn kind(place: Place) -> Option<u8> {
    match place {
        Place::Register(_) => Some(REGISTER),
        Place::Constant(_) => Some(CONSTANT),
        Place::Memory { .. } => Some(MEMORY),
        _ => None,
    }
}

/// `place` は `KIND` の種類であること。
#[inline(always)]
fn read<const KIND: u8, const SIZE: u8>(machine: &Machine, place: Place) -> u32 {
    let value = match place {
        Place::Register(number) if KIND == REGISTER => machine.register(number),
        Place::Constant(value) if KIND == CONSTANT => value,
        Place::Memory { .. } if KIND == MEMORY => {
            let address = machine.address(place);
            return match SIZE {
                4 => machine.memory.long(address),
                _ => machine.memory.byte(address).into(),
            };
        }
        _ => 0,
    };
    if SIZE == 4 { value } else { value & 0xff }
}

#[inline(always)]
fn write<const KIND: u8, const SIZE: u8>(machine: &mut Machine, place: Place, value: u32) {
    match place {
        Place::Register(number) if KIND == REGISTER => {
            let value = if SIZE == 4 {
                value
            } else {
                machine.register(number) & !0xff | value & 0xff
            };
            machine.set_register(number, value);
        }
        Place::Memory { .. } if KIND == MEMORY => {
            let address = machine.address(place);
            if SIZE == 4 {
                machine.memory.set_long(address, value);
            } else {
                machine.memory.write(address, [value as u8]);
            }
        }
        _ => {}
    }
}

fn execute<const OP: u8, const TO: u8, const FROM: u8, const SIZE: u8, const FLAGS: bool>(
    machine: &mut Machine,
    step: &Step,
) {
    let right = match OP {
        INCREMENT | DECREMENT => 1,
        _ => read::<FROM, SIZE>(machine, step.from),
    };
    if OP == MOVE {
        return write::<TO, SIZE>(machine, step.to, right);
    }
    let left = read::<TO, SIZE>(machine, step.to);
    let (value, mut flags) = match OP {
        ADD | INCREMENT => add(left, right, 0, SIZE),
        SUBTRACT | COMPARE | DECREMENT => subtract(left, right, 0, SIZE),
        _ => {
            let value = match OP {
                AND | TEST => left & right,
                OR => left | right,
                _ => left ^ right,
            };
            (value, if FLAGS { value_flags(value, SIZE) } else { 0 })
        }
    };
    if OP != COMPARE && OP != TEST {
        write::<TO, SIZE>(machine, step.to, value);
    }
    if FLAGS {
        // `inc` と `dec` は、桁あふれの印を変えない。
        if OP == INCREMENT || OP == DECREMENT {
            flags = flags & !CARRY | machine.registers.flags & CARRY;
        }
        machine.set_results(flags);
    }
}

/// `movzx`。
fn extend<const FROM: u8, const SIZE: u8>(machine: &mut Machine, step: &Step) {
    let value = read::<FROM, SIZE>(machine, step.from);
    write::<REGISTER, 4>(machine, step.to, value);
}

fn of_operation<const TO: u8, const FROM: u8, const SIZE: u8, const FLAGS: bool>(operation: u8) -> Handler {
    match operation {
        MOVE => execute::<MOVE, TO, FROM, SIZE, FLAGS>,
        ADD => execute::<ADD, TO, FROM, SIZE, FLAGS>,
        SUBTRACT => execute::<SUBTRACT, TO, FROM, SIZE, FLAGS>,
        COMPARE => execute::<COMPARE, TO, FROM, SIZE, FLAGS>,
        AND => execute::<AND, TO, FROM, SIZE, FLAGS>,
        TEST => execute::<TEST, TO, FROM, SIZE, FLAGS>,
        OR => execute::<OR, TO, FROM, SIZE, FLAGS>,
        XOR => execute::<XOR, TO, FROM, SIZE, FLAGS>,
        INCREMENT => execute::<INCREMENT, TO, FROM, SIZE, FLAGS>,
        _ => execute::<DECREMENT, TO, FROM, SIZE, FLAGS>,
    }
}

fn of_size<const TO: u8, const FROM: u8>(operation: u8, size: u8, sets_flags: bool) -> Option<Handler> {
    Some(match (size, sets_flags) {
        (4, false) => of_operation::<TO, FROM, 4, false>(operation),
        (4, true) => of_operation::<TO, FROM, 4, true>(operation),
        (1, false) => of_operation::<TO, FROM, 1, false>(operation),
        (1, true) => of_operation::<TO, FROM, 1, true>(operation),
        _ => return None,
    })
}

fn specialized(step: &Step) -> Option<Handler> {
    let to = kind(step.to)?;
    let operation = match step.operation {
        Operation::Move => MOVE,
        Operation::Add => ADD,
        Operation::Subtract => SUBTRACT,
        Operation::Compare => COMPARE,
        Operation::And => AND,
        Operation::Test => TEST,
        Operation::Or => OR,
        Operation::Xor => XOR,
        Operation::Increment => INCREMENT,
        Operation::Decrement => DECREMENT,
        Operation::MoveZero if step.size == 4 && to == REGISTER => {
            return Some(match (kind(step.from)?, step.detail) {
                (REGISTER, 1) => extend::<REGISTER, 1>,
                (MEMORY, 1) => extend::<MEMORY, 1>,
                _ => return None,
            });
        }
        _ => return None,
    };
    let from = match operation {
        INCREMENT | DECREMENT => CONSTANT,
        _ => kind(step.from)?,
    };
    let (size, flags) = (step.size, step.sets_flags && operation != MOVE);
    match (to, from) {
        (REGISTER, REGISTER) => of_size::<REGISTER, REGISTER>(operation, size, flags),
        (REGISTER, CONSTANT) => of_size::<REGISTER, CONSTANT>(operation, size, flags),
        (REGISTER, MEMORY) => of_size::<REGISTER, MEMORY>(operation, size, flags),
        (MEMORY, REGISTER) => of_size::<MEMORY, REGISTER>(operation, size, flags),
        (MEMORY, CONSTANT) => of_size::<MEMORY, CONSTANT>(operation, size, flags),
        _ => None,
    }
}

pub fn handler(step: &Step) -> Handler {
    specialized(step).unwrap_or(Machine::run_step)
}
