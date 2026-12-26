//! 機械語を中間コードに直す。

use iced_x86::{
    Code as Form, ConditionCode, Decoder, DecoderOptions, FlowControl, Instruction, Mnemonic, OpKind,
    Register,
};

use super::{
    Block, Code, End, MMX_FIRST, NONE,
    Operation::{self, *},
    Place, Step, THREAD_AREA, UNKNOWN,
};

/// 分岐や代入の条件。機械語の番号と同じ並び。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Condition {
    Overflow,
    NotOverflow,
    Below,
    AboveOrEqual,
    Equal,
    NotEqual,
    BelowOrEqual,
    Above,
    Sign,
    NotSign,
    Parity,
    NotParity,
    Less,
    GreaterOrEqual,
    LessOrEqual,
    Greater,
    /// `ecx` が 0。
    CountZero,
    /// `ecx` を 1 減らして、0 でない。
    Loop,
}

impl Condition {
    pub fn from_number(number: u8) -> Option<Self> {
        const ALL: [Condition; 18] = [
            Condition::Overflow,
            Condition::NotOverflow,
            Condition::Below,
            Condition::AboveOrEqual,
            Condition::Equal,
            Condition::NotEqual,
            Condition::BelowOrEqual,
            Condition::Above,
            Condition::Sign,
            Condition::NotSign,
            Condition::Parity,
            Condition::NotParity,
            Condition::Less,
            Condition::GreaterOrEqual,
            Condition::LessOrEqual,
            Condition::Greater,
            Condition::CountZero,
            Condition::Loop,
        ];
        ALL.get(usize::from(number)).copied()
    }
}

fn condition_of(instruction: &Instruction) -> Option<Condition> {
    Some(match instruction.condition_code() {
        ConditionCode::None => return None,
        ConditionCode::o => Condition::Overflow,
        ConditionCode::no => Condition::NotOverflow,
        ConditionCode::b => Condition::Below,
        ConditionCode::ae => Condition::AboveOrEqual,
        ConditionCode::e => Condition::Equal,
        ConditionCode::ne => Condition::NotEqual,
        ConditionCode::be => Condition::BelowOrEqual,
        ConditionCode::a => Condition::Above,
        ConditionCode::s => Condition::Sign,
        ConditionCode::ns => Condition::NotSign,
        ConditionCode::p => Condition::Parity,
        ConditionCode::np => Condition::NotParity,
        ConditionCode::l => Condition::Less,
        ConditionCode::ge => Condition::GreaterOrEqual,
        ConditionCode::le => Condition::LessOrEqual,
        ConditionCode::g => Condition::Greater,
    })
}

fn register(register: Register) -> Option<Place> {
    let number = register.number() as u8;
    Some(if register.is_gpr32() || register.is_gpr16() {
        Place::Register(number)
    } else if register.is_gpr8() {
        if number >= 4 {
            Place::High(number - 4)
        } else {
            Place::Register(number)
        }
    } else if register.is_xmm() {
        Place::Vector(number)
    } else if register.is_mm() {
        Place::Vector(MMX_FIRST + number)
    } else if register.is_st() {
        Place::Stack(number)
    } else {
        return None;
    })
}

fn memory(instruction: &Instruction) -> Option<Place> {
    let number = |register: Register| match register {
        Register::None => Some(NONE),
        register => register.is_gpr32().then(|| register.number() as u8),
    };
    let thread_area = match instruction.segment_prefix() {
        Register::FS => THREAD_AREA,
        Register::GS => return None,
        _ => 0,
    };
    Some(Place::Memory {
        base: number(instruction.memory_base())?,
        index: number(instruction.memory_index())?,
        shift: instruction.memory_index_scale().trailing_zeros() as u8 | thread_area,
        offset: instruction.memory_displacement32(),
    })
}

fn operand(instruction: &Instruction, index: u32) -> Option<Place> {
    if index >= instruction.op_count() {
        return Some(Place::None);
    }
    match instruction.op_kind(index) {
        OpKind::Register => register(instruction.op_register(index)),
        OpKind::Memory => memory(instruction),
        OpKind::Immediate8
        | OpKind::Immediate8_2nd
        | OpKind::Immediate16
        | OpKind::Immediate32
        | OpKind::Immediate8to16
        | OpKind::Immediate8to32 => Some(Place::Constant(instruction.immediate(index) as u32)),
        _ => None,
    }
}

/// 指定した番号の値のバイト数。
fn size_of(instruction: &Instruction, index: u32) -> u8 {
    match instruction.op_kind(index) {
        OpKind::Register => instruction.op_register(index).size() as u8,
        OpKind::Memory => instruction.memory_size().size() as u8,
        _ => 4,
    }
}

/// 演算の種類、値のバイト数、補足。
type Shape = (Operation, u8, u8);

/// 整数の命令。
fn integer(instruction: &Instruction) -> Option<Shape> {
    use Mnemonic as M;
    let size = if instruction.op_count() > 0 {
        size_of(instruction, 0)
    } else {
        4
    };
    let second = || size_of(instruction, 1);
    let condition = || condition_of(instruction).map_or(0, |condition| condition as u8);
    Some(match instruction.mnemonic() {
        M::Mov | M::Movnti => (Move, size, 0),
        M::Movzx => (MoveZero, size, second()),
        M::Movsx => (MoveSigned, size, second()),
        M::Lea => (Address, size, 0),
        M::Xchg => (Exchange, size, 0),
        M::Xadd => (ExchangeAdd, size, 0),
        M::Cmpxchg => (CompareExchange, size, 0),
        M::Cmpxchg8b => (CompareExchange8, 8, 0),
        M::Push => (Push, 4, 0),
        M::Pop => (Pop, 4, 0),
        M::Pushfd => (PushFlags, 4, 0),
        M::Popfd => (PopFlags, 4, 0),
        M::Pushad => (PushAll, 4, 0),
        M::Popad => (PopAll, 4, 0),
        M::Leave => (Leave, 4, 0),
        M::Add => (Add, size, 0),
        M::Adc => (AddCarry, size, 0),
        M::Sub => (Subtract, size, 0),
        M::Sbb => (SubtractBorrow, size, 0),
        M::Cmp => (Compare, size, 0),
        M::And => (And, size, 0),
        M::Or => (Or, size, 0),
        M::Xor => (Xor, size, 0),
        M::Test => (Test, size, 0),
        M::Inc => (Increment, size, 0),
        M::Dec => (Decrement, size, 0),
        M::Neg => (Negate, size, 0),
        M::Not => (Not, size, 0),
        M::Shl | M::Sal => (ShiftLeft, size, 0),
        M::Shr => (ShiftRight, size, 0),
        M::Sar => (ShiftRightSigned, size, 0),
        M::Rol => (RotateLeft, size, 0),
        M::Ror => (RotateRight, size, 0),
        M::Rcl => (RotateLeftCarry, size, 0),
        M::Rcr => (RotateRightCarry, size, 0),
        M::Shld => (ShiftLeftDouble, size, 0),
        M::Shrd => (ShiftRightDouble, size, 0),
        M::Mul => (Multiply, size, 0),
        M::Imul if instruction.op_count() == 1 => (MultiplySigned, size, 0),
        M::Imul => (MultiplyLow, size, 0),
        M::Div => (Divide, size, 0),
        M::Idiv => (DivideSigned, size, 0),
        M::Cwde => (SignExtend, 4, 0),
        M::Cbw => (SignExtend, 2, 0),
        M::Cdq => (SignExtendDouble, 4, 0),
        M::Cwd => (SignExtendDouble, 2, 0),
        M::Bswap => (SwapBytes, 4, 0),
        M::Bt => (BitTest, size, 0),
        M::Bts => (BitSet, size, 0),
        M::Btr => (BitReset, size, 0),
        M::Btc => (BitFlip, size, 0),
        M::Bsf => (ScanForward, size, 0),
        M::Bsr => (ScanReverse, size, 0),
        M::Clc => (ClearCarry, 4, 0),
        M::Stc => (SetCarry, 4, 0),
        M::Cmc => (FlipCarry, 4, 0),
        M::Cld => (ClearDirection, 4, 0),
        M::Std => (SetDirection, 4, 0),
        M::Lahf => (StoreFlags, 1, 0),
        M::Sahf => (LoadFlags, 1, 0),
        M::Cpuid => (Identify, 4, 0),
        M::Rdtsc => (TimeStamp, 4, 0),
        M::Nop
        | M::Pause
        | M::Wait
        | M::Emms
        | M::Femms
        | M::Fnop
        | M::Fnclex
        | M::Prefetchnta
        | M::Prefetcht0
        | M::Prefetcht1
        | M::Prefetcht2
        | M::Prefetchw
        | M::Sfence
        | M::Lfence
        | M::Mfence
        | M::Endbr32 => (Nothing, 4, 0),
        _ if instruction.is_setcc_or_similar() => (SetIf, 1, condition()),
        _ if instruction.is_cmovcc_or_similar() => (MoveIf, size, condition()),
        _ => return None,
    })
}

trait ConditionalForms {
    fn is_setcc_or_similar(&self) -> bool;
    fn is_cmovcc_or_similar(&self) -> bool;
}

impl ConditionalForms for Instruction {
    fn is_setcc_or_similar(&self) -> bool {
        self.condition_code() != ConditionCode::None && self.op_count() == 1
    }

    fn is_cmovcc_or_similar(&self) -> bool {
        self.condition_code() != ConditionCode::None && self.op_count() == 2
    }
}

/// 文字列の命令。補足は、1 なら不一致で、2 なら一致で止まり、4 なら 1 回だけ行う。
fn string(instruction: &Instruction) -> Option<Shape> {
    use Mnemonic as M;
    let (operation, size) = match instruction.mnemonic() {
        M::Movsb => (CopyString, 1),
        M::Movsw => (CopyString, 2),
        M::Movsd if instruction.code() == Form::Movsd_m32_m32 => (CopyString, 4),
        M::Stosb => (StoreString, 1),
        M::Stosw => (StoreString, 2),
        M::Stosd => (StoreString, 4),
        M::Lodsb => (LoadString, 1),
        M::Lodsw => (LoadString, 2),
        M::Lodsd => (LoadString, 4),
        M::Cmpsb => (CompareString, 1),
        M::Cmpsw => (CompareString, 2),
        M::Cmpsd if instruction.code() == Form::Cmpsd_m32_m32 => (CompareString, 4),
        M::Scasb => (ScanString, 1),
        M::Scasw => (ScanString, 2),
        M::Scasd => (ScanString, 4),
        _ => return None,
    };
    let detail = if instruction.has_repne_prefix() {
        2
    } else if instruction.has_rep_prefix() {
        1
    } else {
        4
    };
    Some((operation, size, detail))
}

/// 浮動小数点のスタックの命令。最後の値は、演算の後に取り出す数。
fn float(instruction: &Instruction) -> Option<(Shape, Place, Place, u8)> {
    use Mnemonic as M;
    let top = Place::Stack(0);
    let first = || operand(instruction, 0);
    let size = if instruction.op_count() > 0 && instruction.op_kind(0) == OpKind::Memory {
        size_of(instruction, 0)
    } else {
        10
    };
    let arithmetic = |operation, pops| {
        let (to, from) = match instruction.op_count() {
            0 => (Place::Stack(1), top),
            1 if instruction.op_kind(0) == OpKind::Memory => (top, first()?),
            1 => (first()?, top),
            _ => (first()?, operand(instruction, 1)?),
        };
        Some(((operation, size, 0), to, from, pops))
    };
    // 比べる相手。書かれていなければ、上から 2 番目。
    let compare = |operation, detail, pops| {
        let from = match instruction.op_count() {
            0 => Place::Stack(1),
            1 => first()?,
            _ => operand(instruction, 1)?,
        };
        Some(((operation, size, detail), top, from, pops))
    };
    let simple = |operation| Some(((operation, size, 0), top, Place::None, 0));
    let load = |number: u8| Some(((FloatLoadConstant, 8, number), top, Place::None, 0));
    let store = |operation, pops| Some(((operation, size, 0), first()?, top, pops));
    let conditional = |condition: Condition| {
        Some((
            (FloatMoveIf, 10, condition as u8),
            top,
            operand(instruction, 1)?,
            0,
        ))
    };
    match instruction.mnemonic() {
        M::Fld => Some(((FloatLoad, size, 0), top, first()?, 0)),
        M::Fild => Some(((FloatLoadInteger, size, 0), top, first()?, 0)),
        M::Fld1 => load(0),
        M::Fldl2t => load(1),
        M::Fldl2e => load(2),
        M::Fldpi => load(3),
        M::Fldlg2 => load(4),
        M::Fldln2 => load(5),
        M::Fldz => load(6),
        M::Fst => store(FloatStore, 0),
        M::Fstp => store(FloatStore, 1),
        M::Fist => store(FloatStoreInteger, 0),
        M::Fistp => store(FloatStoreInteger, 1),
        M::Fisttp => store(FloatStoreTruncated, 1),
        M::Fadd => arithmetic(FloatAdd, 0),
        M::Faddp => arithmetic(FloatAdd, 1),
        M::Fsub => arithmetic(FloatSubtract, 0),
        M::Fsubp => arithmetic(FloatSubtract, 1),
        M::Fsubr => arithmetic(FloatSubtractReversed, 0),
        M::Fsubrp => arithmetic(FloatSubtractReversed, 1),
        M::Fmul => arithmetic(FloatMultiply, 0),
        M::Fmulp => arithmetic(FloatMultiply, 1),
        M::Fdiv => arithmetic(FloatDivide, 0),
        M::Fdivp => arithmetic(FloatDivide, 1),
        M::Fdivr => arithmetic(FloatDivideReversed, 0),
        M::Fdivrp => arithmetic(FloatDivideReversed, 1),
        M::Fiadd => arithmetic(FloatIntegerAdd, 0),
        M::Fisub => arithmetic(FloatIntegerSubtract, 0),
        M::Fisubr => arithmetic(FloatIntegerSubtractReversed, 0),
        M::Fimul => arithmetic(FloatIntegerMultiply, 0),
        M::Fidiv => arithmetic(FloatIntegerDivide, 0),
        M::Fidivr => arithmetic(FloatIntegerDivideReversed, 0),
        M::Fchs => simple(FloatNegate),
        M::Fabs => simple(FloatAbsolute),
        M::Fsqrt => simple(FloatRoot),
        M::Frndint => simple(FloatRound),
        M::Fsin => simple(FloatSine),
        M::Fcos => simple(FloatCosine),
        M::Fsincos => simple(FloatSineCosine),
        M::Fptan => simple(FloatTangent),
        M::Fpatan => simple(FloatArcTangent),
        M::F2xm1 => simple(FloatPower),
        M::Fyl2x => simple(FloatLogarithm),
        M::Fyl2xp1 => simple(FloatLogarithmPlusOne),
        M::Fscale => simple(FloatScale),
        M::Fprem => simple(FloatRemainder),
        M::Fprem1 => simple(FloatRemainderNearest),
        M::Fxtract => simple(FloatExtract),
        M::Fxch => {
            let other = if instruction.op_count() == 2 {
                operand(instruction, 1)?
            } else {
                Place::Stack(1)
            };
            Some(((FloatExchange, 10, 0), top, other, 0))
        }
        M::Fcom | M::Fucom => compare(FloatCompare, 0, 0),
        M::Fcomp | M::Fucomp => compare(FloatCompare, 0, 1),
        M::Fcompp | M::Fucompp => compare(FloatCompare, 0, 2),
        M::Ficom => compare(FloatCompare, 1, 0),
        M::Ficomp => compare(FloatCompare, 1, 1),
        M::Ftst => Some(((FloatCompare, 10, 0), top, Place::Constant(0), 0)),
        M::Fcomi | M::Fucomi => compare(FloatCompareFlags, 0, 0),
        M::Fcomip | M::Fucomip => compare(FloatCompareFlags, 0, 1),
        M::Fxam => simple(FloatExamine),
        M::Ffree => Some(((FloatFree, 10, 0), first()?, Place::None, 0)),
        M::Ffreep => Some(((FloatFree, 10, 0), first()?, Place::None, 1)),
        M::Fninit => simple(FloatInitialize),
        M::Fincstp => simple(FloatIncrement),
        M::Fdecstp => simple(FloatDecrement),
        M::Fldcw => Some(((FloatLoadControl, 2, 0), Place::None, first()?, 0)),
        M::Fnstcw => Some(((FloatStoreControl, 2, 0), first()?, Place::None, 0)),
        M::Fnstsw => Some(((FloatStoreStatus, 2, 0), first()?, Place::None, 0)),
        M::Fnstenv => Some(((FloatStoreEnvironment, 4, 0), first()?, Place::None, 0)),
        M::Fldenv => Some(((FloatLoadEnvironment, 4, 0), Place::None, first()?, 0)),
        M::Fnsave => Some(((FloatSave, 4, 0), first()?, Place::None, 0)),
        M::Frstor => Some(((FloatRestore, 4, 0), Place::None, first()?, 0)),
        M::Fcmovb => conditional(Condition::Below),
        M::Fcmove => conditional(Condition::Equal),
        M::Fcmovbe => conditional(Condition::BelowOrEqual),
        M::Fcmovu => conditional(Condition::Parity),
        M::Fcmovnb => conditional(Condition::AboveOrEqual),
        M::Fcmovne => conditional(Condition::NotEqual),
        M::Fcmovnbe => conditional(Condition::Above),
        M::Fcmovnu => conditional(Condition::NotParity),
        _ => None,
    }
}

/// 128 ビットのレジスターの命令。大きさは計算に使う部分、補足は要素のバイト数。
fn vector(instruction: &Instruction) -> Option<Shape> {
    use Mnemonic as M;
    // 補足に加える印。要素が符号のない整数か、整数の最小と最大を求めるとき。
    const UNSIGNED: u8 = 0x80;
    let is_register = |index| instruction.op_kind(index) == OpKind::Register;
    let real = |operation, size, element| Some((operation, size, element));
    let lanes = |operation, element| Some((operation, 16, element));
    match instruction.mnemonic() {
        M::Movaps
        | M::Movups
        | M::Movapd
        | M::Movupd
        | M::Movdqa
        | M::Movdqu
        | M::Movntps
        | M::Movntpd
        | M::Movntdq
        | M::Lddqu => lanes(VectorMove, 16),
        M::Movntq => Some((VectorStoreLow, 8, 8)),
        M::Movq2dq | M::Movdq2q => Some((VectorLoadScalar, 8, 8)),
        M::Pshufw => lanes(ShuffleLow16, 2),
        M::Movss | M::Movsd => {
            let size = if instruction.mnemonic() == M::Movss { 4 } else { 8 };
            if is_register(0) && is_register(1) {
                Some((VectorMove, size, size))
            } else if is_register(0) {
                Some((VectorLoadScalar, size, size))
            } else {
                Some((VectorStoreLow, size, size))
            }
        }
        M::Movd => Some(
            if operand(instruction, 0).is_some_and(|to| matches!(to, Place::Vector(_))) {
                (VectorSet, 4, 4)
            } else {
                (VectorGet, 4, 4)
            },
        ),
        M::Movq if is_register(0) => Some((VectorLoadScalar, 8, 8)),
        M::Movq => Some((VectorStoreLow, 8, 8)),
        M::Movlps | M::Movlpd if is_register(0) => Some((VectorMove, 8, 8)),
        M::Movlps | M::Movlpd => Some((VectorStoreLow, 8, 8)),
        M::Movhps | M::Movhpd if is_register(0) => Some((VectorLoadHigh, 8, 8)),
        M::Movhps | M::Movhpd => Some((VectorStoreHigh, 8, 8)),
        M::Movlhps => Some((VectorLowToHigh, 8, 8)),
        M::Movhlps => Some((VectorHighToLow, 8, 8)),
        M::Addss => real(VectorAdd, 4, 4),
        M::Addsd => real(VectorAdd, 8, 8),
        M::Addps => real(VectorAdd, 16, 4),
        M::Addpd => real(VectorAdd, 16, 8),
        M::Subss => real(VectorSubtract, 4, 4),
        M::Subsd => real(VectorSubtract, 8, 8),
        M::Subps => real(VectorSubtract, 16, 4),
        M::Subpd => real(VectorSubtract, 16, 8),
        M::Mulss => real(VectorMultiply, 4, 4),
        M::Mulsd => real(VectorMultiply, 8, 8),
        M::Mulps => real(VectorMultiply, 16, 4),
        M::Mulpd => real(VectorMultiply, 16, 8),
        M::Divss => real(VectorDivide, 4, 4),
        M::Divsd => real(VectorDivide, 8, 8),
        M::Divps => real(VectorDivide, 16, 4),
        M::Divpd => real(VectorDivide, 16, 8),
        M::Minss => real(VectorMinimum, 4, 4),
        M::Minsd => real(VectorMinimum, 8, 8),
        M::Minps => real(VectorMinimum, 16, 4),
        M::Minpd => real(VectorMinimum, 16, 8),
        M::Maxss => real(VectorMaximum, 4, 4),
        M::Maxsd => real(VectorMaximum, 8, 8),
        M::Maxps => real(VectorMaximum, 16, 4),
        M::Maxpd => real(VectorMaximum, 16, 8),
        M::Sqrtss => real(VectorRoot, 4, 4),
        M::Sqrtsd => real(VectorRoot, 8, 8),
        M::Sqrtps => real(VectorRoot, 16, 4),
        M::Sqrtpd => real(VectorRoot, 16, 8),
        M::Rcpss => real(VectorReciprocal, 4, 4),
        M::Rcpps => real(VectorReciprocal, 16, 4),
        M::Rsqrtss => real(VectorReciprocalRoot, 4, 4),
        M::Rsqrtps => real(VectorReciprocalRoot, 16, 4),
        M::Cmpss => real(VectorCompareReal, 4, 4),
        M::Cmpsd => real(VectorCompareReal, 8, 8),
        M::Cmpps => real(VectorCompareReal, 16, 4),
        M::Cmppd => real(VectorCompareReal, 16, 8),
        M::Comiss | M::Ucomiss => real(VectorCompareFlags, 4, 4),
        M::Comisd | M::Ucomisd => real(VectorCompareFlags, 8, 8),
        M::Andps | M::Andpd | M::Pand => lanes(VectorAnd, 16),
        M::Andnps | M::Andnpd | M::Pandn => lanes(VectorAndNot, 16),
        M::Orps | M::Orpd | M::Por => lanes(VectorOr, 16),
        M::Xorps | M::Xorpd | M::Pxor => lanes(VectorXor, 16),
        M::Cvtsi2ss => real(IntegerToReal, 4, 4),
        M::Cvtsi2sd => real(IntegerToReal, 4, 8),
        M::Cvtss2si => real(RealToInteger, 4, 4),
        M::Cvtsd2si => real(RealToInteger, 8, 8),
        M::Cvttss2si => real(RealToIntegerTruncated, 4, 4),
        M::Cvttsd2si => real(RealToIntegerTruncated, 8, 8),
        M::Cvtss2sd => real(SingleToDouble, 4, 4),
        M::Cvtsd2ss => real(DoubleToSingle, 8, 8),
        M::Cvtdq2ps => lanes(PackedIntegerToSingle, 4),
        M::Cvtdq2pd => real(PackedIntegerToDouble, 8, 4),
        M::Cvtps2dq => lanes(PackedSingleToInteger, 4),
        M::Cvttps2dq => lanes(PackedSingleToIntegerTruncated, 4),
        M::Cvtpd2dq => lanes(PackedDoubleToInteger, 8),
        M::Cvttpd2dq => lanes(PackedDoubleToIntegerTruncated, 8),
        M::Cvtps2pd => real(PackedSingleToDouble, 8, 4),
        M::Cvtpd2ps => lanes(PackedDoubleToSingle, 8),
        M::Pshufd => lanes(Shuffle32, 4),
        M::Pshuflw => lanes(ShuffleLow16, 2),
        M::Pshufhw => lanes(ShuffleHigh16, 2),
        M::Shufps => lanes(ShuffleSingles, 4),
        M::Shufpd => lanes(ShuffleDoubles, 8),
        M::Punpcklbw => lanes(UnpackLow, 1),
        M::Punpcklwd => lanes(UnpackLow, 2),
        M::Punpckldq | M::Unpcklps => lanes(UnpackLow, 4),
        M::Punpcklqdq | M::Unpcklpd => lanes(UnpackLow, 8),
        M::Punpckhbw => lanes(UnpackHigh, 1),
        M::Punpckhwd => lanes(UnpackHigh, 2),
        M::Punpckhdq | M::Unpckhps => lanes(UnpackHigh, 4),
        M::Punpckhqdq | M::Unpckhpd => lanes(UnpackHigh, 8),
        M::Paddb => lanes(LaneAdd, 1),
        M::Paddw => lanes(LaneAdd, 2),
        M::Paddd => lanes(LaneAdd, 4),
        M::Paddq => lanes(LaneAdd, 8),
        M::Psubb => lanes(LaneSubtract, 1),
        M::Psubw => lanes(LaneSubtract, 2),
        M::Psubd => lanes(LaneSubtract, 4),
        M::Psubq => lanes(LaneSubtract, 8),
        M::Paddsb => lanes(LaneAddSaturated, 1),
        M::Paddsw => lanes(LaneAddSaturated, 2),
        M::Paddusb => lanes(LaneAddUnsignedSaturated, 1),
        M::Paddusw => lanes(LaneAddUnsignedSaturated, 2),
        M::Psubsb => lanes(LaneSubtractSaturated, 1),
        M::Psubsw => lanes(LaneSubtractSaturated, 2),
        M::Psubusb => lanes(LaneSubtractUnsignedSaturated, 1),
        M::Psubusw => lanes(LaneSubtractUnsignedSaturated, 2),
        M::Pmullw => lanes(LaneMultiplyLow, 2),
        M::Pmulhw => lanes(LaneMultiplyHigh, 2),
        M::Pmulhuw => lanes(LaneMultiplyHighUnsigned, 2),
        M::Pmaddwd => lanes(LaneMultiplyAdd, 2),
        M::Pmuludq => lanes(LaneMultiplyWide, 4),
        M::Pcmpeqb => lanes(LaneEqual, 1),
        M::Pcmpeqw => lanes(LaneEqual, 2),
        M::Pcmpeqd => lanes(LaneEqual, 4),
        M::Pcmpgtb => lanes(LaneGreater, 1),
        M::Pcmpgtw => lanes(LaneGreater, 2),
        M::Pcmpgtd => lanes(LaneGreater, 4),
        M::Pminub => lanes(LaneMinimum, 1 | UNSIGNED),
        M::Pminsw => lanes(LaneMinimum, 2),
        M::Pmaxub => lanes(LaneMaximum, 1 | UNSIGNED),
        M::Pmaxsw => lanes(LaneMaximum, 2),
        M::Pavgb => lanes(LaneAverage, 1),
        M::Pavgw => lanes(LaneAverage, 2),
        M::Psadbw => lanes(LaneDifferences, 1),
        M::Psllw => lanes(LaneShiftLeft, 2),
        M::Pslld => lanes(LaneShiftLeft, 4),
        M::Psllq => lanes(LaneShiftLeft, 8),
        M::Psrlw => lanes(LaneShiftRight, 2),
        M::Psrld => lanes(LaneShiftRight, 4),
        M::Psrlq => lanes(LaneShiftRight, 8),
        M::Psraw => lanes(LaneShiftRightSigned, 2),
        M::Psrad => lanes(LaneShiftRightSigned, 4),
        M::Pslldq => lanes(BytesShiftLeft, 16),
        M::Psrldq => lanes(BytesShiftRight, 16),
        M::Packsswb => lanes(PackSigned, 2),
        M::Packssdw => lanes(PackSigned, 4),
        M::Packuswb => lanes(PackUnsigned, 2),
        M::Pmovmskb => lanes(MaskBytes, 1),
        M::Movmskps => lanes(MaskReals, 4),
        M::Movmskpd => lanes(MaskReals, 8),
        M::Pextrw => lanes(ExtractWord, 2),
        M::Pinsrw => Some((InsertWord, 2, 2)),
        M::Ldmxcsr => Some((LoadVectorControl, 4, 0)),
        M::Stmxcsr => Some((StoreVectorControl, 4, 0)),
        _ => None,
    }
}

/// 分岐でない命令を直す。対応していなければ `None`。
fn step(instruction: &Instruction) -> Option<Step> {
    let make = |(operation, size, detail): Shape, to, from, third| Step {
        operation,
        size,
        detail,
        sets_flags: true,
        to,
        from,
        third,
    };
    if let Some((shape, to, from, pops)) = float(instruction) {
        return Some(make(shape, to, from, Place::Constant(pops.into())));
    }
    // 掛け算と割り算で、相手のレジスターが省かれていないように見える命令がある。
    let uses_mmx = (0..instruction.op_count()).any(|index| {
        instruction.op_kind(index) == OpKind::Register && instruction.op_register(index).is_mm()
    });
    if uses_mmx {
        let (operation, size, detail) = vector(instruction)?;
        // MMX のレジスターは 64 ビット。
        let shape = (operation, size.min(8), detail);
        return Some(make(
            shape,
            operand(instruction, 0)?,
            operand(instruction, 1)?,
            operand(instruction, 2)?,
        ));
    }
    if let Some(shape) = string(instruction) {
        return Some(make(shape, Place::None, Place::None, Place::None));
    }
    let shape = vector(instruction).or_else(|| integer(instruction))?;
    if shape.0 == Nothing {
        return Some(make(shape, Place::None, Place::None, Place::None));
    }
    Some(make(
        shape,
        operand(instruction, 0)?,
        operand(instruction, 1)?,
        operand(instruction, 2)?,
    ))
}

/// 前の状態 (フラグ) を使う演算か。
fn reads_flags(step: &Step) -> bool {
    matches!(
        step.operation,
        AddCarry
            | SubtractBorrow
            | SetIf
            | MoveIf
            | PushFlags
            | StoreFlags
            | FlipCarry
            | RotateLeftCarry
            | RotateRightCarry
            | FloatMoveIf
            // 状態の一部を残す。
            | Increment
            | Decrement
            | ShiftLeft
            | ShiftRight
            | ShiftRightSigned
            | ShiftLeftDouble
            | ShiftRightDouble
            | RotateLeft
            | RotateRight
            | BitTest
            | BitSet
            | BitReset
            | BitFlip
            | ScanForward
            | ScanReverse
            | ClearCarry
            | SetCarry
            | ClearDirection
            | SetDirection
            | LoadFlags
            | CompareString
            | ScanString
    )
}

/// 状態 (フラグ) をすべて書き換える演算か。
fn replaces_flags(step: &Step) -> bool {
    matches!(
        step.operation,
        Add | Subtract | Compare | And | Or | Xor | Test | Negate | VectorCompareFlags | FloatCompareFlags
    )
}

impl Code {
    /// `address` から始まるブロックを直して加える。`bytes` は `address` からの機械語。
    pub fn translate(&mut self, address: u32, bytes: &[u8]) -> u32 {
        /// 1 つのブロックに入れる命令の数の上限。
        const MAX_STEPS: usize = 128;
        let mut decoder = Decoder::with_ip(32, bytes, address.into(), DecoderOptions::NONE);
        let mut steps: Vec<Step> = Vec::new();
        let mut instruction = Instruction::default();
        let (mut end, mut target) = (End::Next, UNKNOWN);
        let mut next = address;
        while steps.len() < MAX_STEPS {
            if !decoder.can_decode() {
                end = End::Unsupported;
                break;
            }
            decoder.decode_out(&mut instruction);
            let flow = instruction.flow_control();
            if flow == FlowControl::Next {
                let Some(step) = step(&instruction) else {
                    end = End::Unsupported;
                    break;
                };
                next = instruction.next_ip32();
                if step.operation != Nothing {
                    steps.push(step);
                }
                continue;
            }
            end = match flow {
                FlowControl::UnconditionalBranch => End::Jump,
                FlowControl::ConditionalBranch => match instruction.mnemonic() {
                    Mnemonic::Jecxz => End::Branch(Condition::CountZero),
                    Mnemonic::Loop => End::Branch(Condition::Loop),
                    _ => condition_of(&instruction).map_or(End::Unsupported, End::Branch),
                },
                FlowControl::Call => End::Call,
                FlowControl::Return => End::Return(if instruction.op_count() > 0 {
                    instruction.immediate16()
                } else {
                    0
                }),
                FlowControl::IndirectBranch => operand(&instruction, 0).map_or(End::Unsupported, End::JumpTo),
                FlowControl::IndirectCall => operand(&instruction, 0).map_or(End::Unsupported, End::CallTo),
                _ => End::Unsupported,
            };
            if matches!(end, End::Jump | End::Branch(_) | End::Call) {
                target = instruction.near_branch32();
            }
            if end != End::Unsupported {
                next = instruction.next_ip32();
            }
            break;
        }
        drop_unused_flags(&mut steps);
        let start = self.steps.len() as u32;
        self.steps.extend(steps);
        self.add(Block {
            address,
            steps: start..self.steps.len() as u32,
            end,
            target,
            next,
            links: [UNKNOWN; 2],
        })
    }
}

/// すぐ後で上書きされる状態 (フラグ) は、求めないことにする。
fn drop_unused_flags(steps: &mut [Step]) {
    let mut is_used = true;
    for step in steps.iter_mut().rev() {
        step.sets_flags = is_used;
        if reads_flags(step) {
            is_used = true;
        } else if replaces_flags(step) {
            is_used = false;
        }
    }
}
