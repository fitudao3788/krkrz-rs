use iced_x86::code_asm::*;

use super::{Exit, HOST, Machine, RESULTS, memory::START};
use crate::code::{Code, EAX, ESP};

const CODE: u32 = 0x10_0000;
const DATA: u32 = 0x20_0000;

fn machine(code: &[u8]) -> Machine {
    let mut machine = Machine::default();
    machine.memory.grow(DATA + 0x1000 - START);
    machine.memory.write_all(CODE, code);
    machine.codes.push(Code::new(CODE..CODE + 0x1000));
    machine.registers.next = CODE;
    machine.set_register(ESP, DATA + 0x800);
    machine
}

/// 足し算を繰り返す関数を呼び出し、値と、スタックが元に戻ることを確かめる。
#[test]
fn runs_function() {
    let mut assembler = CodeAssembler::new(32).unwrap();
    let mut again = assembler.create_label();
    assembler.mov(ecx, dword_ptr(esp + 4)).unwrap();
    assembler.xor(eax, eax).unwrap();
    assembler.set_label(&mut again).unwrap();
    assembler.add(eax, ecx).unwrap();
    assembler.dec(ecx).unwrap();
    assembler.jne(again).unwrap();
    assembler.ret_1(4).unwrap();
    let mut machine = machine(&assembler.assemble(CODE.into()).unwrap());
    machine.push(100);
    machine.push(HOST);
    assert_eq!(machine.run(), Exit::Host(HOST));
    assert_eq!(machine.register(EAX), 5050);
    assert_eq!(machine.register(ESP), DATA + 0x800);
}

#[test]
fn reports_faults() {
    // mov eax, [0]
    let mut faulty = machine(&[0xa1, 0, 0, 0, 0, 0xc3]);
    assert_eq!(
        faulty.run(),
        Exit::Fault {
            address: 0,
            block: CODE
        }
    );
    // hlt
    let mut unsupported = machine(&[0xf4]);
    assert_eq!(unsupported.run(), Exit::Unsupported(CODE));
}

/// 別に作った答えと比べる。答えのファイルは、環境変数で指定する。
#[test]
#[ignore = "答えのファイルが要る"]
fn matches_reference() {
    struct Reader<'a>(&'a [u8]);
    impl<'a> Reader<'a> {
        fn take(&mut self, size: usize) -> &'a [u8] {
            let (part, rest) = self.0.split_at(size);
            self.0 = rest;
            part
        }
        fn long(&mut self) -> u32 {
            u32::from_le_bytes(self.take(4).try_into().unwrap())
        }
        fn vectors(&mut self) -> [u128; 8] {
            std::array::from_fn(|_| u128::from_le_bytes(self.take(16).try_into().unwrap()))
        }
    }
    let data = std::fs::read(std::env::var("KRKRZ_X86_CASES").unwrap()).unwrap();
    let mut reader = Reader(&data);
    let mut wrong = std::collections::BTreeMap::<String, (usize, String)>::new();
    let mut count = 0;
    while !reader.0.is_empty() {
        let sizes = reader.take(2);
        let checked = reader.long();
        let code = reader.take(sizes[0].into());
        let text = String::from_utf8_lossy(reader.take(sizes[1].into())).into_owned();
        let mut code = code.to_vec();
        code.push(0xf4);
        let mut machine = machine(&code);
        machine.registers.general = std::array::from_fn(|_| reader.long());
        machine.registers.flags = reader.long() & RESULTS;
        machine.registers.vectors[..8].copy_from_slice(&reader.vectors());
        machine.memory.write_all(DATA, reader.take(64));
        let exit = machine.run();
        let general: [u32; 8] = std::array::from_fn(|_| reader.long());
        let flags = reader.long();
        let vectors = reader.vectors();
        let memory = reader.take(64);
        count += 1;
        let mut difference = String::new();
        if exit != Exit::Unsupported(CODE + u32::from(sizes[0])) {
            difference += &format!(" {exit:x?}");
        }
        if general != machine.registers.general {
            difference += &format!(" {general:x?} != {:x?}", machine.registers.general);
        }
        if (flags ^ machine.registers.flags) & checked != 0 {
            difference += &format!(" flags {flags:x} != {:x}", machine.registers.flags);
        }
        for (index, (right, ours)) in vectors.iter().zip(machine.registers.vectors).enumerate() {
            if *right != ours {
                difference += &format!(" xmm{index} {right:032x} != {ours:032x}");
            }
        }
        let ours = machine.memory.slice(DATA, 64).unwrap();
        if ours != memory {
            difference += &format!(" {memory:02x?} != {ours:02x?}");
        }
        if !difference.is_empty() {
            let name = text.split_whitespace().next().unwrap_or_default().to_owned();
            let entry = wrong.entry(name).or_insert((0, format!("{text}:{difference}")));
            entry.0 += 1;
        }
    }
    for (count, example) in wrong.values() {
        println!("{count} {example}");
    }
    assert!(
        wrong.is_empty(),
        "{count} 件のうち、違う命令が {} 種類",
        wrong.len()
    );
}
