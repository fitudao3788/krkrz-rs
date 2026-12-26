//! 32 ビットの x86 の機械語から作る中間コード。

mod cache;
mod translate;

use std::ops::Range;

pub use translate::Condition;

/// 汎用レジスターの番号。
pub const EAX: u8 = 0;
pub const ECX: u8 = 1;
pub const EDX: u8 = 2;
pub const EBX: u8 = 3;
pub const ESP: u8 = 4;
pub const EBP: u8 = 5;
pub const ESI: u8 = 6;
pub const EDI: u8 = 7;
/// 使わないレジスター。
pub const NONE: u8 = 8;

/// 値のあるところ。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    None,
    Register(u8),
    /// レジスターの下から 2 番目のバイト。
    High(u8),
    Vector(u8),
    /// 浮動小数点のスタックの、上からの番号。
    Stack(u8),
    Constant(u32),
    Memory {
        base: u8,
        index: u8,
        /// 下位の 2 ビットは `index` をずらす量。残りは、スレッドの領域を基準にするかどうか。
        shift: u8,
        offset: u32,
    },
}

/// `Place::Memory` の `shift` に加える印。
pub const THREAD_AREA: u8 = 0x80;
/// ベクトルのレジスターのうち、MMX の始まる番号。
pub const MMX_FIRST: u8 = 8;

macro_rules! operations {
    ($($name:ident),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Operation { $($name),* }

        const OPERATIONS: &[Operation] = &[$(Operation::$name),*];
    };
}

operations! {
    // 整数。
    Move, MoveZero, MoveSigned, Address, Exchange, ExchangeAdd, CompareExchange, CompareExchange8,
    Push, Pop, PushFlags, PopFlags, PushAll, PopAll, Leave,
    Add, AddCarry, Subtract, SubtractBorrow, Compare, And, Or, Xor, Test, Increment, Decrement,
    Negate, Not, ShiftLeft, ShiftRight, ShiftRightSigned, RotateLeft, RotateRight, RotateLeftCarry,
    RotateRightCarry, ShiftLeftDouble, ShiftRightDouble, Multiply, MultiplySigned, MultiplyLow,
    Divide, DivideSigned, SignExtend, SignExtendDouble, SetIf, MoveIf, SwapBytes,
    BitTest, BitSet, BitReset, BitFlip, ScanForward, ScanReverse,
    ClearCarry, SetCarry, FlipCarry, ClearDirection, SetDirection, StoreFlags, LoadFlags,
    CopyString, StoreString, LoadString, CompareString, ScanString,
    Identify, TimeStamp, Nothing,
    // 浮動小数点のスタック。`third` は、演算の後に取り出す数。
    FloatLoad, FloatLoadInteger, FloatLoadConstant, FloatStore, FloatStoreInteger, FloatStoreTruncated,
    FloatAdd, FloatSubtract, FloatSubtractReversed, FloatMultiply, FloatDivide, FloatDivideReversed,
    FloatIntegerAdd, FloatIntegerSubtract, FloatIntegerSubtractReversed, FloatIntegerMultiply,
    FloatIntegerDivide, FloatIntegerDivideReversed,
    FloatNegate, FloatAbsolute, FloatRoot, FloatRound, FloatSine, FloatCosine, FloatSineCosine,
    FloatTangent, FloatArcTangent, FloatPower, FloatLogarithm, FloatLogarithmPlusOne, FloatScale,
    FloatRemainder, FloatRemainderNearest, FloatExtract,
    FloatExchange, FloatCompare, FloatCompareFlags, FloatExamine, FloatFree, FloatInitialize,
    FloatIncrement, FloatDecrement, FloatLoadControl, FloatStoreControl, FloatStoreStatus, FloatMoveIf, FloatStoreEnvironment, FloatLoadEnvironment, FloatSave, FloatRestore,
    // 128 ビットのレジスター。
    VectorMove, VectorLoadScalar, VectorStoreLow, VectorStoreHigh, VectorLoadHigh, VectorLowToHigh,
    VectorHighToLow, VectorSet, VectorGet,
    VectorAdd, VectorSubtract, VectorMultiply, VectorDivide, VectorMinimum, VectorMaximum, VectorRoot,
    VectorReciprocal, VectorReciprocalRoot, VectorCompareReal, VectorCompareFlags,
    VectorAnd, VectorAndNot, VectorOr, VectorXor,
    IntegerToReal, RealToInteger, RealToIntegerTruncated, SingleToDouble, DoubleToSingle,
    PackedIntegerToSingle, PackedIntegerToDouble, PackedSingleToInteger, PackedSingleToIntegerTruncated,
    PackedDoubleToInteger, PackedDoubleToIntegerTruncated, PackedSingleToDouble, PackedDoubleToSingle,
    Shuffle32, ShuffleLow16, ShuffleHigh16, ShuffleSingles, ShuffleDoubles, UnpackLow, UnpackHigh,
    LaneAdd, LaneSubtract, LaneAddSaturated, LaneAddUnsignedSaturated, LaneSubtractSaturated,
    LaneSubtractUnsignedSaturated, LaneMultiplyLow, LaneMultiplyHigh, LaneMultiplyHighUnsigned,
    LaneMultiplyAdd, LaneMultiplyWide, LaneEqual, LaneGreater, LaneMinimum, LaneMaximum,
    LaneAverage, LaneDifferences, LaneShiftLeft, LaneShiftRight, LaneShiftRightSigned,
    BytesShiftLeft, BytesShiftRight, PackSigned, PackUnsigned, MaskBytes, MaskReals,
    ExtractWord, InsertWord, LoadVectorControl, StoreVectorControl,
}

/// 中間コードの 1 命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub operation: Operation,
    /// 扱う値のバイト数。
    pub size: u8,
    /// 演算の種類ごとの補足。ベクトルでは要素のバイト数、比較では条件。
    pub detail: u8,
    /// 結果の状態 (フラグ) が、後で使われるかどうか。
    pub sets_flags: bool,
    pub to: Place,
    pub from: Place,
    pub third: Place,
}

/// ブロックの終わり方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// 続きのブロックへ進む。
    Next,
    Jump,
    /// 条件が合えば `target` へ、合わなければ `next` へ進む。
    Branch(Condition),
    Call,
    JumpTo(Place),
    CallTo(Place),
    /// 戻るときに捨てる引数のバイト数。
    Return(u16),
    /// 実行できない命令。
    Unsupported,
}

/// 途中へ飛び込まれない、ひと続きの命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub address: u32,
    pub steps: Range<u32>,
    pub end: End,
    pub target: u32,
    pub next: u32,
    /// `target` と `next` のブロックの番号。まだ調べていなければ `UNKNOWN`。
    pub links: [u32; 2],
}

pub const UNKNOWN: u32 = u32::MAX;

/// 1 つの DLL の中間コード。
#[derive(Debug, Default)]
pub struct Code {
    /// 命令のある範囲の先頭のアドレス。
    base: u32,
    pub steps: Vec<Step>,
    /// `steps` を実行する関数。初めて実行するときに決める。
    pub handlers: Vec<crate::machine::fast::Handler>,
    pub blocks: Vec<Block>,
    /// アドレスごとの、ブロックの番号に 1 を足したもの。
    index: Vec<u32>,
}

impl Code {
    pub fn new(range: Range<u32>) -> Self {
        Self {
            base: range.start,
            steps: Vec::new(),
            handlers: Vec::new(),
            blocks: Vec::new(),
            index: vec![0; range.len()],
        }
    }

    pub fn contains(&self, address: u32) -> bool {
        (address.wrapping_sub(self.base) as usize) < self.index.len()
    }

    pub fn find(&self, address: u32) -> Option<u32> {
        let index = self.index.get(address.wrapping_sub(self.base) as usize)?;
        index.checked_sub(1)
    }

    fn add(&mut self, block: Block) -> u32 {
        let number = self.blocks.len() as u32;
        if let Some(index) = self.index.get_mut(block.address.wrapping_sub(self.base) as usize) {
            *index = number + 1;
        }
        self.blocks.push(block);
        number
    }
}
