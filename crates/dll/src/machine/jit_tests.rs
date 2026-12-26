//! 機械語にした結果が、解釈と同じになることを確かめる。

use iced_x86::code_asm::*;

use super::{Exit, HOST, Machine, jit::HOT, memory::START};
use crate::code::{Code, ESP};

const CODE: u32 = 0x10_0000;
const DATA: u32 = 0x20_0000;
const RESULTS_AT: u32 = 0x30_0000;
const END: u32 = 0x38_0000;
/// 機械語にするまでの回数より、十分に多くする。
const ROUNDS: u32 = HOT * 4;

fn machine(code: &[u8], is_compiling: bool) -> Machine {
    let mut machine = Machine::default();
    machine.memory.grow(END - START);
    machine.memory.write_all(CODE, code);
    machine.codes.push(Code::new(CODE..CODE + 0x4000));
    machine.registers.next = CODE;
    machine.set_register(ESP, DATA + 0x800);
    machine.push(HOST);
    if !is_compiling {
        machine.jit.disable();
    }
    machine
}

/// 同じ機械語を 2 通りで実行し、止まった理由、レジスター、メモリーを比べる。
fn compare(code: &[u8]) -> Exit {
    let run = |is_compiling| {
        let mut machine = machine(code, is_compiling);
        let mut exit = machine.run();
        while exit == Exit::Yield {
            exit = machine.run();
        }
        (exit, machine)
    };
    let (expected, interpreted) = run(false);
    let (actual, compiled) = run(true);
    assert!(compiled.jit.compiled() > 0, "機械語が作られていない");
    assert_eq!(actual, expected);
    assert_eq!(compiled.registers.general, interpreted.registers.general);
    assert_eq!(compiled.registers.flags, interpreted.registers.flags);
    let size = END - START;
    let differs = compiled
        .memory
        .slice(START, size)
        .zip(interpreted.memory.slice(START, size))
        .and_then(|(left, right)| left.iter().zip(right).position(|(left, right)| left != right));
    assert_eq!(differs.map(|at| START + at as u32), None);
    actual
}

/// 値と状態を、`edi` の指す場所に書き足す。
fn record(assembler: &mut CodeAssembler) -> Result<(), IcedError> {
    assembler.pushfd()?;
    assembler.pop(ebp)?;
    assembler.mov(dword_ptr(edi), eax)?;
    assembler.mov(dword_ptr(edi + 4), ebp)?;
    assembler.lea(edi, dword_ptr(edi + 8))
}

/// 値を変えながら `body` を繰り返す関数。`eax` と `ebx` は 2 つの入力。
fn repeated(body: impl Fn(&mut CodeAssembler) -> Result<(), IcedError>) -> Vec<u8> {
    let assemble = || -> Result<Vec<u8>, IcedError> {
        let mut assembler = CodeAssembler::new(32)?;
        let mut again = assembler.create_label();
        assembler.mov(ecx, ROUNDS)?;
        assembler.mov(esi, DATA)?;
        assembler.mov(edi, RESULTS_AT)?;
        assembler.mov(edx, 0x9e37_79b9u32)?;
        assembler.set_label(&mut again)?;
        // 入力は、回ごとに大きく変える。
        assembler.imul_3(edx, edx, 0x0019_660d)?;
        assembler.add(edx, 0x3c6e_f35f)?;
        assembler.mov(eax, edx)?;
        assembler.mov(ebx, edx)?;
        assembler.ror(ebx, 13)?;
        assembler.mov(dword_ptr(esi), ebx)?;
        body(&mut assembler)?;
        assembler.dec(ecx)?;
        assembler.jne(again)?;
        assembler.ret()?;
        assembler.assemble(CODE.into())
    };
    assemble().expect("組み立てられる")
}

#[test]
fn matches_arithmetic() {
    let code = repeated(|a| {
        a.add(eax, ebx)?;
        record(a)?;
        a.adc(eax, dword_ptr(esi))?;
        record(a)?;
        a.sub(ax, bx)?;
        record(a)?;
        a.sbb(al, bh)?;
        record(a)?;
        a.cmp(ah, bl)?;
        record(a)?;
        a.inc(al)?;
        record(a)?;
        a.dec(ax)?;
        record(a)?;
        a.neg(eax)?;
        record(a)?;
        a.not(eax)?;
        record(a)?;
        a.and(eax, ebx)?;
        record(a)?;
        a.or(byte_ptr(esi + 1), al)?;
        record(a)?;
        a.xor(word_ptr(esi + 2), bx)?;
        record(a)?;
        a.test(eax, ebx)?;
        record(a)?;
        a.add(dword_ptr(esi + ecx * 4 + 0x1000), eax)?;
        record(a)
    });
    assert_eq!(compare(&code), Exit::Host(HOST));
}

#[test]
fn matches_shifts_and_moves() {
    let code = repeated(|a| {
        a.shl(eax, 1)?;
        record(a)?;
        a.shl(al, 7)?;
        record(a)?;
        a.shr(ebx, 5)?;
        record(a)?;
        a.shr(bx, 15)?;
        record(a)?;
        a.sar(eax, 31)?;
        record(a)?;
        a.sar(al, 3)?;
        record(a)?;
        a.mov(eax, edx)?;
        a.movzx(ebp, ah)?;
        a.add(eax, ebp)?;
        a.movsx(ebp, bx)?;
        a.add(eax, ebp)?;
        a.movsx(bx, byte_ptr(esi))?;
        a.mov(bh, al)?;
        a.imul_2(eax, ebx)?;
        a.lea(eax, dword_ptr(eax + ebx * 8 + 17))?;
        a.push(eax)?;
        a.push(dword_ptr(esp))?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        record(a)?;
        // 機械語にしない命令の前後で、状態が受け渡されること。
        a.bswap(eax)?;
        a.rol(eax, 3)?;
        record(a)
    });
    assert_eq!(compare(&code), Exit::Host(HOST));
}

#[test]
fn matches_conditions() {
    let code = repeated(|a| {
        a.and(ebx, 0x8000_0001u32 as i32)?;
        a.and(eax, 0x8000_0001u32 as i32)?;
        a.xor(ebp, ebp)?;
        macro_rules! each {
            ($($set:ident $move:ident),*) => {$(
                a.cmp(eax, ebx)?;
                a.$set(byte_ptr(esi + 8))?;
                a.$move(ebp, edx)?;
                a.add(ebp, dword_ptr(esi + 8))?;
            )*};
        }
        each!(
            seto cmovo, setno cmovno, setb cmovb, setae cmovae, sete cmove, setne cmovne,
            setbe cmovbe, seta cmova, sets cmovs, setns cmovns, setp cmovp, setnp cmovnp,
            setl cmovl, setge cmovge, setle cmovle, setg cmovg
        );
        a.mov(eax, ebp)?;
        record(a)
    });
    assert_eq!(compare(&code), Exit::Host(HOST));
}

#[test]
fn matches_faults() {
    let code = repeated(|a| {
        a.mov(eax, edi)?;
        a.sub(eax, RESULTS_AT)?;
        a.shl(eax, 8)?;
        a.mov(eax, dword_ptr(eax + DATA))?;
        record(a)
    });
    assert!(matches!(compare(&code), Exit::Fault { .. }));
}

/// `xmm0` と `xmm1` を書き足し、入力に戻す。
fn record_vectors(assembler: &mut CodeAssembler) -> Result<(), IcedError> {
    assembler.movdqu(xmmword_ptr(edi), xmm0)?;
    assembler.lea(edi, dword_ptr(edi + 16))?;
    assembler.movdqu(xmm0, xmmword_ptr(esi))?;
    assembler.movdqu(xmm1, xmmword_ptr(esi + 16))
}

/// 16 バイトの 2 つの入力を、`esi` に作ってから `body` を繰り返す。
fn repeated_vectors(body: impl Fn(&mut CodeAssembler) -> Result<(), IcedError>) -> Vec<u8> {
    repeated(|a| {
        for (index, turn) in (0..8).zip([3, 7, 11, 17, 19, 23, 29, 5]) {
            a.ror(eax, turn)?;
            a.add(eax, ebx)?;
            a.mov(dword_ptr(esi + index * 4), eax)?;
        }
        a.movdqu(xmm0, xmmword_ptr(esi))?;
        a.movdqu(xmm1, xmmword_ptr(esi + 16))?;
        a.movq(mm0, qword_ptr(esi))?;
        a.movq(mm1, qword_ptr(esi + 16))?;
        body(a)?;
        // 結果が多いので、同じ場所を使い回し、合計に混ぜる。
        a.mov(edi, RESULTS_AT)?;
        a.movdqu(xmm7, xmmword_ptr(RESULTS_AT))?;
        a.paddd(xmm6, xmm7)
    })
}

macro_rules! check_vectors {
    ($name:ident, $($instruction:ident),* $(,)?) => {
        #[test]
        fn $name() {
            let code = repeated_vectors(|a| {
                $(
                    a.$instruction(xmm0, xmm1)?;
                    record_vectors(a)?;
                    a.movdqu(xmm2, xmmword_ptr(edi - 16))?;
                    a.paddq(xmm5, xmm2)?;
                    a.pxor(xmm4, xmm5)?;
                )*
                Ok(())
            });
            assert_eq!(compare(&code), Exit::Host(HOST));
        }
    };
}

check_vectors!(
    matches_integer_lanes,
    paddb,
    paddw,
    paddd,
    psubb,
    psubw,
    psubd,
    paddsb,
    paddsw,
    paddusb,
    paddusw,
    psubsb,
    psubsw,
    psubusb,
    psubusw,
    pmullw,
    pmulhw,
    pmulhuw,
    pmaddwd,
    pcmpeqb,
    pcmpeqw,
    pcmpeqd,
    pcmpgtb,
    pcmpgtw,
    pcmpgtd,
    pminub,
    pmaxub,
    pminsw,
    pmaxsw,
    pavgb,
    pavgw,
    pand,
    pandn,
    por,
    pxor,
);

check_vectors!(
    matches_packing,
    punpcklbw,
    punpcklwd,
    punpckldq,
    punpcklqdq,
    punpckhbw,
    punpckhwd,
    punpckhdq,
    punpckhqdq,
    packsswb,
    packssdw,
    packuswb,
    movss,
    movsd_2,
    movlhps,
    movhlps,
);

check_vectors!(
    matches_reals,
    addps,
    subps,
    mulps,
    divps,
    minps,
    maxps,
    sqrtps,
    addss,
    mulss,
    addpd,
    subpd,
    mulpd,
    divpd,
    addsd,
    cmpeqps,
    cmpltps,
    cmpleps,
    cmpneqps,
    cvtdq2ps,
    cvtss2sd,
    cvtsd2ss,
);

#[test]
fn matches_mmx() {
    let code = repeated_vectors(|a| {
        macro_rules! each {
            ($($instruction:ident),*) => {$(
                a.$instruction(mm0, mm1)?;
                a.movq(qword_ptr(edi), mm0)?;
                a.add(edi, 8)?;
                a.movq(mm0, qword_ptr(esi))?;
            )*};
        }
        each!(
            paddusb, psubsw, pmullw, pmulhw, punpcklbw, punpckhbw, punpcklwd, packuswb, packssdw
        );
        a.pshufw(mm0, mm1, 0x1b)?;
        a.psllw(mm0, 3)?;
        a.psrlq(mm0, 11)?;
        a.movd(eax, mm0)?;
        a.movq(qword_ptr(edi), mm0)?;
        a.add(edi, 8)?;
        record(a)
    });
    assert_eq!(compare(&code), Exit::Host(HOST));
}

#[test]
fn matches_shuffles_and_shifts() {
    let code = repeated_vectors(|a| {
        macro_rules! run {
            ($($instruction:ident($($argument:expr),*)),*) => {$(
                a.$instruction($($argument),*)?;
                record_vectors(a)?;
                a.paddq(xmm5, xmmword_ptr(edi - 16))?;
            )*};
        }
        run!(
            pshufd(xmm0, xmm1, 0x1b),
            pshuflw(xmm0, xmm1, 0x4e),
            pshufhw(xmm0, xmm1, 0x93),
            shufps(xmm0, xmm1, 0x72),
            shufpd(xmm0, xmm1, 1),
            psllw(xmm0, 3),
            pslld(xmm0, 9),
            psllq(xmm0, 17),
            psrlw(xmm0, 16),
            psrld(xmm0, 1),
            psraw(xmm0, 40),
            psrad(xmm0, 5),
            pslldq(xmm0, 5),
            psrldq(xmm0, 7)
        );
        a.pmovmskb(eax, xmm1)?;
        record(a)
    });
    assert_eq!(compare(&code), Exit::Host(HOST));
}

#[test]
fn matches_floating_point() {
    let code = repeated(|a| {
        a.mov(dword_ptr(esi + 4), eax)?;
        a.fild(dword_ptr(esi))?;
        a.fild(word_ptr(esi + 4))?;
        a.fld(st1)?;
        a.fadd_2(st0, st1)?;
        a.fstp(qword_ptr(edi))?;
        a.fmul_2(st0, st1)?;
        a.fsub(dword_ptr(esi + 4))?;
        a.fst(qword_ptr(edi + 8))?;
        a.fidiv(dword_ptr(esi))?;
        a.fiadd(word_ptr(esi + 6))?;
        a.fstp(dword_ptr(edi + 16))?;
        a.fld(qword_ptr(edi))?;
        a.fsubrp(st1, st0)?;
        a.fistp(qword_ptr(edi + 24))?;
        a.lea(edi, dword_ptr(edi + 32))
    });
    assert_eq!(compare(&code), Exit::Host(HOST));
}
