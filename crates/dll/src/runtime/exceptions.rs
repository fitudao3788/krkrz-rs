//! 例外の処理。`catch` へ直接移れるように、DLL と同じ機械語として動かす。

use iced_x86::{IcedError, code_asm::*};

pub struct Handlers {
    pub code: Vec<u8>,
    /// `RaiseException` の、`code` の中での位置。
    pub raise: u32,
    /// `RtlUnwind` の、`code` の中での位置。
    pub unwind: u32,
}

const RECORD_SIZE: i32 = 80;
const CONTEXT_SIZE: i32 = 716;
/// 一覧の終わりを表す値。
const LAST: i32 = -1;

/// 登録された処理を順に呼ぶ。`unhandled` は、どこでも受け取られなかったときに呼ぶ関数。
pub fn assemble(origin: u32, unhandled: u32) -> Result<Handlers, IcedError> {
    let mut code = CodeAssembler::new(32)?;
    let record = ebp - 16 - RECORD_SIZE;
    let context = ebp - 16 - RECORD_SIZE - CONTEXT_SIZE;
    let head = dword_ptr(0).fs();

    // 関数の始まりと、処理を 1 つ呼ぶ部分は、どちらの関数でも同じ。
    let begin = |code: &mut CodeAssembler| -> Result<(), IcedError> {
        code.push(ebp)?;
        code.mov(ebp, esp)?;
        code.sub(esp, 16 + RECORD_SIZE + CONTEXT_SIZE)?;
        code.push(ebx)?;
        code.push(esi)?;
        code.push(edi)
    };
    let finish = |code: &mut CodeAssembler| -> Result<(), IcedError> {
        code.pop(edi)?;
        code.pop(esi)?;
        code.pop(ebx)?;
        code.leave()?;
        code.ret_1(16)
    };
    let call_handler = |code: &mut CodeAssembler| -> Result<(), IcedError> {
        code.lea(eax, dword_ptr(ebp - 4))?;
        code.push(eax)?;
        code.lea(eax, dword_ptr(context))?;
        code.push(eax)?;
        code.push(ebx)?;
        code.push(esi)?;
        code.call(dword_ptr(ebx + 4))?;
        code.add(esp, 16)
    };

    // RaiseException(番号, 印, 引数の数, 引数)
    let (mut search, mut found, mut lost) = (code.create_label(), code.create_label(), code.create_label());
    let mut no_parameters = code.create_label();
    begin(&mut code)?;
    code.lea(esi, dword_ptr(record))?;
    code.mov(eax, dword_ptr(ebp + 8))?;
    code.mov(dword_ptr(esi), eax)?;
    code.mov(eax, dword_ptr(ebp + 12))?;
    code.and(eax, 1)?;
    code.mov(dword_ptr(esi + 4), eax)?;
    code.mov(dword_ptr(esi + 8), 0)?;
    code.mov(eax, dword_ptr(ebp + 4))?;
    code.mov(dword_ptr(esi + 12), eax)?;
    code.xor(ecx, ecx)?;
    code.mov(edx, dword_ptr(ebp + 20))?;
    code.test(edx, edx)?;
    code.je(no_parameters)?;
    code.mov(ecx, dword_ptr(ebp + 16))?;
    code.set_label(&mut no_parameters)?;
    code.mov(dword_ptr(esi + 16), ecx)?;
    code.push(esi)?;
    code.lea(edi, dword_ptr(esi + 20))?;
    code.mov(esi, edx)?;
    code.rep().movsd()?;
    code.pop(esi)?;
    code.mov(ebx, head)?;
    code.set_label(&mut search)?;
    code.cmp(ebx, LAST)?;
    code.je(lost)?;
    call_handler(&mut code)?;
    code.test(eax, eax)?;
    code.je(found)?;
    code.mov(ebx, dword_ptr(ebx))?;
    code.jmp(search)?;
    code.set_label(&mut lost)?;
    code.mov(eax, unhandled)?;
    code.call(eax)?;
    code.set_label(&mut found)?;
    finish(&mut code)?;

    // RtlUnwind(戻る先の登録, 戻る先, 例外, 値)
    let (mut own, mut next, mut done) = (code.create_label(), code.create_label(), code.create_label());
    let mut unwind = code.create_label();
    code.set_label(&mut unwind)?;
    begin(&mut code)?;
    code.mov(esi, dword_ptr(ebp + 16))?;
    code.test(esi, esi)?;
    code.jne(own)?;
    code.lea(esi, dword_ptr(record))?;
    code.mov(dword_ptr(esi), 0xc000_0027u32)?;
    code.mov(dword_ptr(esi + 4), 0)?;
    code.mov(dword_ptr(esi + 8), 0)?;
    code.mov(dword_ptr(esi + 12), 0)?;
    code.mov(dword_ptr(esi + 16), 0)?;
    code.set_label(&mut own)?;
    code.or(dword_ptr(esi + 4), 2)?;
    code.cmp(dword_ptr(ebp + 8), 0)?;
    code.jne(next)?;
    code.or(dword_ptr(esi + 4), 4)?;
    code.set_label(&mut next)?;
    code.mov(ebx, head)?;
    code.cmp(ebx, dword_ptr(ebp + 8))?;
    code.je(done)?;
    code.cmp(ebx, LAST)?;
    code.je(done)?;
    call_handler(&mut code)?;
    code.mov(eax, dword_ptr(ebx))?;
    code.mov(head, eax)?;
    code.jmp(next)?;
    code.set_label(&mut done)?;
    code.mov(eax, dword_ptr(ebp + 20))?;
    finish(&mut code)?;

    let block = code.assemble_options(
        origin.into(),
        iced_x86::BlockEncoderOptions::RETURN_NEW_INSTRUCTION_OFFSETS,
    )?;
    let unwind = block.label_ip(&unwind)? as u32 - origin;
    Ok(Handlers {
        code: block.inner.code_buffer,
        raise: 0,
        unwind,
    })
}
