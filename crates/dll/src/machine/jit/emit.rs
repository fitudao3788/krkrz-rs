//! 生成中の関数と、レジスターとメモリーの読み書き。

use std::mem::offset_of;

use cranelift_codegen::{
    ir::{self, AbiParam, InstBuilder, MemFlagsData, Value, condcodes::IntCC, types},
    isa::TargetFrontendConfig,
};
use cranelift_frontend::{FunctionBuilder, Variable};
use cranelift_jit::JITModule;
use cranelift_module::Module;

use super::Outcome;
use crate::{
    code::{ESP, Place, Step, THREAD_AREA},
    machine::{Machine, Registers, memory::START},
};

extern "C" fn run_step(machine: *mut Machine, step: *const Step) -> u32 {
    // SAFETY: 機械語は、受け取った `Machine` と、残してある命令の写しを渡す。
    let (machine, step) = unsafe { (&mut *machine, &*step) };
    machine.run_step(step);
    machine.memory.has_fault().into()
}

extern "C" fn fail(machine: *mut Machine, address: u32) {
    // SAFETY: 機械語は、受け取った `Machine` を渡す。
    unsafe { &mut *machine }.memory.fail(address);
}

pub(super) struct Emit<'a> {
    pub builder: FunctionBuilder<'a>,
    pub machine: Value,
    base: Value,
    length: Value,
    pub(super) registers: [Variable; 8],
    pub(super) flags: Variable,
    /// 範囲の外を使ったら 1。
    faulted: Variable,
    /// 理由を受け取って戻る。
    exit: ir::Block,
    run_signature: ir::SigRef,
    fail_signature: ir::SigRef,
    pointer: ir::Type,
}

fn general_at(number: usize) -> i32 {
    (offset_of!(Machine, registers) + offset_of!(Registers, general) + number * 4) as i32
}

fn flags_at() -> i32 {
    (offset_of!(Machine, registers) + offset_of!(Registers, flags)) as i32
}

impl<'a> Emit<'a> {
    pub fn new(mut builder: FunctionBuilder<'a>, module: &JITModule) -> Self {
        let pointer = module.target_config().pointer_type();
        let mut run_signature = module.make_signature();
        run_signature.params.extend([pointer, pointer].map(AbiParam::new));
        run_signature.returns.push(AbiParam::new(types::I32));
        let mut fail_signature = module.make_signature();
        fail_signature
            .params
            .extend([pointer, types::I32].map(AbiParam::new));
        let run_signature = builder.import_signature(run_signature);
        let fail_signature = builder.import_signature(fail_signature);

        let prologue = builder.create_block();
        builder.append_block_params_for_function_params(prologue);
        builder.switch_to_block(prologue);
        let [machine, base, length] = [0, 1, 2].map(|index| builder.block_params(prologue)[index]);
        let registers = [(); 8].map(|()| builder.declare_var(types::I32));
        let flags = builder.declare_var(types::I32);
        let faulted = builder.declare_var(types::I32);
        let exit = builder.create_block();
        builder.append_block_param(exit, types::I32);
        let mut emit = Self {
            builder,
            machine,
            base,
            length,
            registers,
            flags,
            faulted,
            exit,
            run_signature,
            fail_signature,
            pointer,
        };
        emit.reload();
        let zero = emit.constant(0);
        emit.builder.def_var(faulted, zero);
        emit
    }

    pub fn finish(mut self, target: TargetFrontendConfig) {
        self.builder.switch_to_block(self.exit);
        let reason = self.builder.block_params(self.exit)[0];
        self.builder.ins().return_(&[reason]);
        self.builder.seal_all_blocks();
        self.builder.finalize(target);
    }

    pub fn discard(&mut self, size: u32) {
        let variable = self.registers[ESP as usize];
        let top = self.builder.use_var(variable);
        let top = self.builder.ins().iadd_imm_s(top, i64::from(size));
        self.builder.def_var(variable, top);
    }

    /// 範囲の外を使っていたら、`block` で止まる。
    pub fn stop_on_fault(&mut self, block: u32) {
        let (bad, good) = (self.builder.create_block(), self.builder.create_block());
        let faulted = self.builder.use_var(self.faulted);
        self.builder.ins().brif(faulted, bad, &[], good, &[]);
        self.builder.switch_to_block(bad);
        let block = self.constant(block);
        self.leave(block, Outcome::Fault);
        self.builder.switch_to_block(good);
    }

    pub fn constant(&mut self, value: u32) -> Value {
        self.builder.ins().iconst(types::I32, i64::from(value as i32))
    }

    fn reload(&mut self) {
        for number in 0..8 {
            let value = self.builder.ins().load(
                types::I32,
                MemFlagsData::trusted(),
                self.machine,
                general_at(number),
            );
            self.builder.def_var(self.registers[number], value);
        }
        let value = self
            .builder
            .ins()
            .load(types::I32, MemFlagsData::trusted(), self.machine, flags_at());
        self.builder.def_var(self.flags, value);
    }

    fn save(&mut self) {
        for number in 0..8 {
            let value = self.builder.use_var(self.registers[number]);
            self.builder
                .ins()
                .store(MemFlagsData::trusted(), value, self.machine, general_at(number));
        }
        let value = self.builder.use_var(self.flags);
        self.builder
            .ins()
            .store(MemFlagsData::trusted(), value, self.machine, flags_at());
    }

    /// 状態を書き戻し、`next` を続きのアドレスにして戻る。
    pub fn leave(&mut self, next: Value, reason: Outcome) {
        self.save();
        let next_at = (offset_of!(Machine, registers) + offset_of!(Registers, next)) as i32;
        self.builder
            .ins()
            .store(MemFlagsData::trusted(), next, self.machine, next_at);
        let reason = self.constant(reason as u32);
        self.builder.ins().jump(self.exit, &[reason.into()]);
    }

    pub fn register(&mut self, number: u8) -> Value {
        self.builder.use_var(self.registers[usize::from(number & 7)])
    }

    pub fn address(&mut self, place: Place, with_area: bool) -> Value {
        let Place::Memory {
            base,
            index,
            shift,
            offset,
        } = place
        else {
            return self.constant(0);
        };
        let mut address = self.constant(offset);
        if base < 8 {
            let value = self.register(base);
            address = self.builder.ins().iadd(address, value);
        }
        if index < 8 {
            let value = self.register(index);
            let value = self.builder.ins().ishl_imm_u(value, i64::from(shift & 3));
            address = self.builder.ins().iadd(address, value);
        }
        if with_area && shift & THREAD_AREA != 0 {
            let at = (offset_of!(Machine, registers) + offset_of!(Registers, thread_area)) as i32;
            let area = self
                .builder
                .ins()
                .load(types::I32, MemFlagsData::trusted(), self.machine, at);
            address = self.builder.ins().iadd(address, area);
        }
        address
    }

    /// 範囲の中なら `inside`、外なら記録する側へ分かれる。続きのブロックを返す。
    fn check(&mut self, address: Value, size: u8) -> (ir::Block, ir::Block) {
        let wide = self.builder.ins().uextend(types::I64, address);
        let from_start = self.builder.ins().iadd_imm_s(wide, -i64::from(START));
        let limit = self
            .builder
            .ins()
            .iadd_imm_s(self.length, -i64::from(START) - i64::from(size));
        let is_inside = self
            .builder
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, from_start, limit);
        let (inside, outside) = (self.builder.create_block(), self.builder.create_block());
        self.builder.set_cold_block(outside);
        self.builder.ins().brif(is_inside, inside, &[], outside, &[]);
        self.builder.switch_to_block(outside);
        let function = self.builder.ins().iconst(self.pointer, fail as *const () as i64);
        self.builder
            .ins()
            .call_indirect(self.fail_signature, function, &[self.machine, address]);
        let one = self.constant(1);
        self.builder.def_var(self.faulted, one);
        (inside, outside)
    }

    fn host_address(&mut self, address: Value) -> Value {
        let wide = self.builder.ins().uextend(types::I64, address);
        self.builder.ins().iadd(self.base, wide)
    }

    pub fn read_memory(&mut self, address: Value, size: u8) -> Value {
        let after = self.builder.create_block();
        let value = self.builder.append_block_param(after, types::I32);
        let (inside, _) = self.check(address, size);
        let zero = self.constant(0);
        self.builder.ins().jump(after, &[zero.into()]);
        self.builder.switch_to_block(inside);
        let at = self.host_address(address);
        let flags = MemFlagsData::new().with_notrap();
        let loaded = match size {
            4 => self.builder.ins().load(types::I32, flags, at, 0),
            2 => self.builder.ins().uload16(types::I32, flags, at, 0),
            _ => self.builder.ins().uload8(types::I32, flags, at, 0),
        };
        self.builder.ins().jump(after, &[loaded.into()]);
        self.builder.switch_to_block(after);
        value
    }

    /// 整数より大きい値や小数を読む。範囲の外なら 0。
    pub fn read_wide(&mut self, address: Value, size: u8, ty: ir::Type) -> Value {
        let after = self.builder.create_block();
        let value = self.builder.append_block_param(after, ty);
        let (inside, _) = self.check(address, size);
        let zero = match ty {
            types::F32 => self.builder.ins().f32const(0.0),
            types::F64 => self.builder.ins().f64const(0.0),
            types::I64 => self.builder.ins().iconst(types::I64, 0),
            types::I32 => self.constant(0),
            _ => {
                let data = ir::ConstantData::from(&[0u8; 16][..]);
                let constant = self.builder.func.dfg.constants.insert(data);
                self.builder.ins().vconst(ty, constant)
            }
        };
        self.builder.ins().jump(after, &[zero.into()]);
        self.builder.switch_to_block(inside);
        let at = self.host_address(address);
        let loaded = self
            .builder
            .ins()
            .load(ty, MemFlagsData::new().with_notrap(), at, 0);
        self.builder.ins().jump(after, &[loaded.into()]);
        self.builder.switch_to_block(after);
        value
    }

    pub fn write_wide(&mut self, address: Value, size: u8, value: Value) {
        let after = self.builder.create_block();
        let (inside, _) = self.check(address, size);
        self.builder.ins().jump(after, &[]);
        self.builder.switch_to_block(inside);
        let at = self.host_address(address);
        self.builder
            .ins()
            .store(MemFlagsData::new().with_notrap(), value, at, 0);
        self.builder.ins().jump(after, &[]);
        self.builder.switch_to_block(after);
    }

    pub fn write_memory(&mut self, address: Value, size: u8, value: Value) {
        let after = self.builder.create_block();
        let (inside, _) = self.check(address, size);
        self.builder.ins().jump(after, &[]);
        self.builder.switch_to_block(inside);
        let at = self.host_address(address);
        let flags = MemFlagsData::new().with_notrap();
        match size {
            4 => self.builder.ins().store(flags, value, at, 0),
            2 => self.builder.ins().istore16(flags, value, at, 0),
            _ => self.builder.ins().istore8(flags, value, at, 0),
        };
        self.builder.ins().jump(after, &[]);
        self.builder.switch_to_block(after);
    }

    pub fn masked(&mut self, value: Value, size: u8) -> Value {
        match size {
            4 => value,
            2 => self.builder.ins().band_imm_s(value, 0xffff),
            _ => self.builder.ins().band_imm_s(value, 0xff),
        }
    }

    pub fn load(&mut self, place: Place, size: u8) -> Value {
        match place {
            Place::Register(number) => {
                let value = self.register(number);
                self.masked(value, size)
            }
            Place::High(number) => {
                let value = self.register(number);
                let value = self.builder.ins().ushr_imm_u(value, 8);
                self.masked(value, 1)
            }
            Place::Constant(value) => {
                let value = self.constant(value);
                self.masked(value, size)
            }
            Place::Memory { .. } => {
                let address = self.address(place, true);
                self.read_memory(address, size)
            }
            _ => self.constant(0),
        }
    }

    pub fn store(&mut self, place: Place, size: u8, value: Value) {
        match place {
            Place::Register(number) => {
                let variable = self.registers[usize::from(number & 7)];
                let value = if size == 4 {
                    value
                } else {
                    let keep = if size == 2 { 0xffff_0000u32 } else { 0xffff_ff00 };
                    let old = self.builder.use_var(variable);
                    let old = self.builder.ins().band_imm_s(old, i64::from(keep as i32));
                    let new = self.masked(value, size);
                    self.builder.ins().bor(old, new)
                };
                self.builder.def_var(variable, value);
            }
            Place::High(number) => {
                let variable = self.registers[usize::from(number & 7)];
                let old = self.builder.use_var(variable);
                let old = self
                    .builder
                    .ins()
                    .band_imm_s(old, i64::from(0xffff_00ffu32 as i32));
                let new = self.masked(value, 1);
                let new = self.builder.ins().ishl_imm_u(new, 8);
                let value = self.builder.ins().bor(old, new);
                self.builder.def_var(variable, value);
            }
            Place::Memory { .. } => {
                let address = self.address(place, true);
                self.write_memory(address, size, value);
            }
            _ => {}
        }
    }

    pub fn push(&mut self, value: Value) {
        let variable = self.registers[ESP as usize];
        let top = self.builder.use_var(variable);
        let top = self.builder.ins().iadd_imm_s(top, -4);
        self.builder.def_var(variable, top);
        self.write_memory(top, 4, value);
    }

    pub fn pop(&mut self) -> Value {
        let variable = self.registers[ESP as usize];
        let top = self.builder.use_var(variable);
        let next = self.builder.ins().iadd_imm_s(top, 4);
        self.builder.def_var(variable, next);
        self.read_memory(top, 4)
    }

    /// 命令を解釈にまかせる。`step` は、機械語より長く残るものであること。
    pub fn call_interpreter(&mut self, step: &Step) {
        self.save();
        let pointer = self
            .builder
            .ins()
            .iconst(self.pointer, step as *const Step as i64);
        let function = self
            .builder
            .ins()
            .iconst(self.pointer, run_step as *const () as i64);
        let call = self
            .builder
            .ins()
            .call_indirect(self.run_signature, function, &[self.machine, pointer]);
        let fault = self.builder.inst_results(call)[0];
        self.builder.def_var(self.faulted, fault);
        self.reload();
    }
}
