//! つながっているブロックを集めて、1 つの関数にする。

use std::{collections::HashMap, mem::offset_of};

use cranelift_codegen::{
    ir::{self, AbiParam, InstBuilder, MemFlagsData, types},
    settings::{self, Configurable},
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Module, default_libcall_names};

use super::{Function, Outcome, emit::Emit};
use crate::{
    code::{Code, End, Step},
    machine::Machine,
};

/// 1 つの関数にまとめるブロックの数の上限。
const REGION_LIMIT: usize = 128;

pub struct Compiler {
    /// 捨てるときに取り出すため `Option`。
    module: Option<JITModule>,
    context: FunctionBuilderContext,
    /// 機械語が解釈にまかせる命令の写し。機械語がアドレスを持つので、動かさない。
    kept: Vec<Box<[Step]>>,
}

impl Drop for Compiler {
    fn drop(&mut self) {
        if let Some(module) = self.module.take() {
            // SAFETY: 機械語を呼ぶ `Region` は、この `Compiler` と一緒に `Jit` が捨てる。
            unsafe { module.free_memory() };
        }
    }
}

/// `entry` から、直接の行き先でつながるブロックの番号。
fn connected_blocks(code: &Code, entry: u32) -> Vec<u32> {
    let mut numbers = vec![entry];
    let mut at = 0;
    while at < numbers.len() {
        let block = &code.blocks[numbers[at] as usize];
        let nexts: &[u32] = match block.end {
            End::Next => &[block.next],
            End::Jump => &[block.target],
            End::Branch(_) => &[block.target, block.next],
            _ => &[],
        };
        for number in nexts.iter().filter_map(|address| code.find(*address)) {
            if numbers.len() < REGION_LIMIT && !numbers.contains(&number) {
                numbers.push(number);
            }
        }
        at += 1;
    }
    numbers
}

impl Compiler {
    pub fn new() -> Option<Self> {
        let mut flags = settings::builder();
        let options = [
            ("opt_level", "speed"),
            ("use_colocated_libcalls", "false"),
            ("is_pic", "false"),
            // 大きな関数でも、スタックの番人の領域を飛び越さないようにする。
            ("enable_probestack", "true"),
            ("probestack_strategy", "inline"),
        ];
        for (name, value) in options {
            flags.set(name, value).ok()?;
        }
        let isa = cranelift_native::builder()
            .ok()?
            .finish(settings::Flags::new(flags))
            .ok()?;
        if isa.pointer_bytes() != 8 {
            return None;
        }
        let builder = JITBuilder::with_isa(isa, default_libcall_names());
        Some(Self {
            module: Some(JITModule::new(builder)),
            context: FunctionBuilderContext::new(),
            kept: Vec::new(),
        })
    }

    pub fn compile(&mut self, code: &Code, entry: u32) -> Option<Function> {
        let module = self.module.as_mut()?;
        let numbers = connected_blocks(code, entry);
        let steps: Box<[Step]> = numbers
            .iter()
            .flat_map(|number| {
                let range = &code.blocks[*number as usize].steps;
                &code.steps[range.start as usize..range.end as usize]
            })
            .copied()
            .collect();

        let pointer = module.target_config().pointer_type();
        let mut context = module.make_context();
        let signature = &mut context.func.signature;
        signature
            .params
            .extend([pointer, pointer, types::I64].map(AbiParam::new));
        signature.returns.push(AbiParam::new(types::I32));
        let builder = FunctionBuilder::new(&mut context.func, &mut self.context);
        let mut emit = Emit::new(builder, module);
        build(&mut emit, code, &numbers, &steps);
        emit.finish(module.target_config());

        let function = module.declare_anonymous_function(&context.func.signature).ok()?;
        let defined = module.define_function(function, &mut context);
        module.clear_context(&mut context);
        defined.ok()?;
        module.finalize_definitions().ok()?;
        self.kept.push(steps);
        let address = module.get_finalized_function(function);
        // SAFETY: 上で決めた引数と戻り値の関数。
        Some(unsafe { std::mem::transmute::<*const u8, Function>(address) })
    }
}

/// `steps` は、`numbers` のブロックの命令を順に並べた写し。
fn build(emit: &mut Emit, code: &Code, numbers: &[u32], steps: &[Step]) {
    let labels: HashMap<u32, ir::Block> = numbers
        .iter()
        .map(|number| (code.blocks[*number as usize].address, emit.builder.create_block()))
        .collect();
    emit.builder
        .ins()
        .jump(labels[&code.blocks[numbers[0] as usize].address], &[]);

    let mut steps = steps.iter();
    for number in numbers {
        let block = &code.blocks[*number as usize];
        emit.builder.switch_to_block(labels[&block.address]);
        spend_budget(emit, block.address);
        for step in steps.by_ref().take(block.steps.len()) {
            emit.step(step);
        }

        // 行き先とスタックは、範囲の外を調べる前に決める。
        let mut computed = None;
        match block.end {
            End::Call => {
                let back = emit.constant(block.next);
                emit.push(back);
            }
            End::JumpTo(place) => computed = Some(emit.load(place, 4)),
            End::CallTo(place) => {
                computed = Some(emit.load(place, 4));
                let back = emit.constant(block.next);
                emit.push(back);
            }
            End::Return(size) => {
                computed = Some(emit.pop());
                emit.discard(size.into());
            }
            _ => {}
        }
        let holds = match block.end {
            End::Branch(condition) => Some(emit.holds(condition)),
            _ => None,
        };
        emit.stop_on_fault(block.address);

        let go = |emit: &mut Emit, address: u32| match labels.get(&address) {
            Some(label) => {
                emit.builder.ins().jump(*label, &[]);
            }
            None => {
                let next = emit.constant(address);
                emit.leave(next, Outcome::Continue);
            }
        };
        match block.end {
            End::Next => go(emit, block.next),
            End::Jump | End::Call => go(emit, block.target),
            End::Branch(_) => {
                let (yes, no) = (emit.builder.create_block(), emit.builder.create_block());
                let holds = holds.expect("分岐の条件は求めてある");
                emit.builder.ins().brif(holds, yes, &[], no, &[]);
                emit.builder.switch_to_block(yes);
                go(emit, block.target);
                emit.builder.switch_to_block(no);
                go(emit, block.next);
            }
            End::Unsupported => {
                let address = emit.constant(block.next);
                emit.leave(address, Outcome::Unsupported);
            }
            End::JumpTo(_) | End::CallTo(_) | End::Return(_) => {
                let next = computed.expect("行き先は求めてある");
                emit.leave(next, Outcome::Continue);
            }
        }
    }
}

/// ブロックを 1 つ数え、残りがなくなれば止まる。
fn spend_budget(emit: &mut Emit, address: u32) {
    let at = offset_of!(Machine, budget) as i32;
    let machine = emit.machine;
    let budget = emit
        .builder
        .ins()
        .load(types::I32, MemFlagsData::trusted(), machine, at);
    let budget = emit.builder.ins().iadd_imm_s(budget, -1);
    emit.builder
        .ins()
        .store(MemFlagsData::trusted(), budget, machine, at);
    let (stop, go) = (emit.builder.create_block(), emit.builder.create_block());
    emit.builder.ins().brif(budget, go, &[], stop, &[]);
    emit.builder.switch_to_block(stop);
    let address = emit.constant(address);
    emit.leave(address, Outcome::Yield);
    emit.builder.switch_to_block(go);
}
