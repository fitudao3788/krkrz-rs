//! DLL を動かす場所。DLL と Rust の関数が、互いを呼び出せるようにする。

mod exceptions;
mod heap;
mod image;
mod signature;
mod threads;

use std::{
    any::Any,
    cell::RefCell,
    collections::{HashMap, VecDeque},
    rc::Rc,
};

use krkrz_tjs2::{Error, Result};

use crate::kirikiri::LentPixels;
use crate::{
    code::{Code, EAX, EDX, ESP},
    machine::{Exit, HOST, Machine, memory::Memory},
};
pub use heap::Heap;
pub use image::{Module, load};
pub use threads::{Object, Scheduler, Wait};

/// Rust で作った、DLL から呼ばれる関数。引数は、必ずすべて読む。
pub type HostFunction = fn(&mut Arguments) -> Result<u64>;
type SharedFunction = Rc<dyn Fn(&mut Arguments) -> Result<u64>>;

/// 引数を、どちらが片付けるか。
#[derive(Clone, Copy)]
pub enum Cleanup {
    /// 呼んだ側。吉里吉里のインターフェースの関数。
    Caller,
    /// 呼ばれた側。Windows の関数と、名前で探す吉里吉里の関数。
    Function,
}

struct Host {
    cleanup: Cleanup,
    name: String,
    /// 署名から分かる、引数のバイト数。
    argument_size: Option<u32>,
    function: Option<SharedFunction>,
}

/// `call` から戻るときの行き先。
const RETURN: u32 = HOST;
/// `call` の外へ出る例外を受け取るところ。
const BOUNDARY: u32 = HOST + 1;
const UNHANDLED: u32 = HOST + 2;
/// スレッドの関数から戻るときの行き先。
const THREAD_EXIT: u32 = HOST + 3;
const FIRST_FUNCTION: u32 = HOST + 4;

/// C++ の例外を表す番号と、その引数の先頭の印。
const CPP_EXCEPTION: u32 = 0xe06d_7363;
const CPP_MAGIC: u32 = 0x1993_0520;
const NON_CONTINUABLE: u32 = 1;
const UNWINDING: u32 = 2 | 4;
/// 覚えておく例外の数。
const KEPT_ERRORS: usize = 16;

const STACK_SIZE: u32 = 0x10_0000;
/// スレッドの領域の大きさと、その中で使う場所。
const THREAD_SIZE: u32 = 0x1000;
const THREAD_STORAGE_POINTER: u32 = 0x2c;
const THREAD_STORAGE: u32 = 0x800;
/// スレッドの領域の中の、プロセスの情報 (PEB) の場所。
const PROCESS_POINTER: u32 = 0x30;
/// プロセスの情報と、その中の起動の引数の大きさ。
const PROCESS_SIZE: u32 = 0x100;

pub struct Runtime {
    pub machine: Machine,
    pub heap: Heap,
    pub modules: Vec<Module>,
    hosts: Vec<Host>,
    names: HashMap<String, u32>,
    raise: u32,
    throw_information: u32,
    /// DLL へ渡した例外。
    errors: VecDeque<(u32, Error)>,
    /// 各部が使う状態。型ごとに 1 つ持つ。
    states: Vec<Rc<dyn Any>>,
    /// 実行している DLL の関数の、呼び出しの深さ。
    depth: u32,
    pub threads: Scheduler,
    /// 呼んでいる関数が、後で呼び直すように求めた。
    is_blocked: bool,
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // スレッドの終わりには DLL を呼べないので、後始末の要るオブジェクトはそのままにする。
        std::mem::take(&mut self.states)
            .into_iter()
            .for_each(std::mem::forget);
    }
}

thread_local!(static RUNTIME: RefCell<Option<Runtime>> = const { RefCell::new(None) });

/// 状態を使う。`operation` の中では、DLL を呼んだり、スクリプトのオブジェクトを捨てたりしない。
pub fn with<T>(operation: impl FnOnce(&mut Runtime) -> T) -> T {
    RUNTIME.with_borrow_mut(|runtime| operation(runtime.get_or_insert_with(Runtime::new)))
}

/// 終了の途中でなければ、状態を使う。
pub fn try_with<T>(operation: impl FnOnce(&mut Runtime) -> T) -> Option<T> {
    RUNTIME
        .try_with(|runtime| runtime.try_borrow_mut().ok()?.as_mut().map(operation))
        .ok()
        .flatten()
}

/// `T` 型の状態。
pub fn state<T: Any + Default>() -> Rc<T> {
    with(|runtime| {
        let known = runtime
            .states
            .iter()
            .find_map(|state| state.clone().downcast().ok());
        known.unwrap_or_else(|| {
            let state = Rc::new(T::default());
            runtime.states.push(state.clone());
            state
        })
    })
}

impl Runtime {
    /// DLL の関数を実行しているか。
    pub fn is_running(&self) -> bool {
        self.depth > 0
    }

    fn new() -> Self {
        let mut runtime = Self {
            machine: Machine::default(),
            heap: Heap::default(),
            modules: Vec::new(),
            hosts: Vec::new(),
            names: HashMap::new(),
            raise: 0,
            depth: 0,
            throw_information: 0,
            errors: VecDeque::new(),
            states: Vec::new(),
            threads: Scheduler::default(),
            is_blocked: false,
        };
        let stack = runtime.memory().grow(STACK_SIZE);
        let thread = runtime.memory().grow(THREAD_SIZE);
        runtime.machine.set_register(ESP, stack + STACK_SIZE - 64);
        runtime.machine.registers.thread_area = thread;
        let values = [
            (0, u32::MAX),
            (4, stack + STACK_SIZE),
            (8, stack),
            (0x18, thread),
            (THREAD_STORAGE_POINTER, thread + THREAD_STORAGE),
        ];
        for (offset, value) in values {
            runtime.memory().set_long(thread + offset, value);
        }
        runtime.prepare_exceptions();
        // CRT が、起動の引数の情報を読む。
        let process = runtime.allocate(PROCESS_SIZE);
        let parameters = runtime.allocate(PROCESS_SIZE);
        runtime.memory().set_long(process + 0x10, parameters);
        runtime.memory().set_long(thread + PROCESS_POINTER, process);
        crate::windows::register(&mut runtime);
        crate::kirikiri::register(&mut runtime);
        runtime
    }

    fn prepare_exceptions(&mut self) {
        let origin = self.memory().grow(0x1000);
        let handlers = exceptions::assemble(origin, UNHANDLED).expect("例外の処理は組み立てられる");
        let code = &handlers.code;
        self.memory().write_all(origin, code);
        self.machine
            .codes
            .push(Code::new(origin..origin + code.len() as u32));
        self.raise = origin + handlers.raise;
        self.names.insert("RaiseException".into(), self.raise);
        self.names.insert("RtlUnwind".into(), origin + handlers.unwind);
        // Rust の側の例外の、C++ での型。
        const TYPES: [&[u8]; 2] = [b".?AVeTJSError@@\0", b".?AVeTJS@@\0"];
        let types = self.allocate(4 + 4 * TYPES.len() as u32);
        self.memory().set_long(types, TYPES.len() as u32);
        for (index, name) in (1..).zip(TYPES) {
            let descriptor = self.allocate(8 + name.len() as u32);
            self.memory().write_all(descriptor + 8, name);
            let catchable = self.allocate(28);
            self.memory().set_long(catchable + 4, descriptor);
            self.memory().set_long(catchable + 12, u32::MAX);
            self.memory().set_long(catchable + 20, 8);
            self.memory().set_long(types + index * 4, catchable);
        }
        self.throw_information = self.allocate(16);
        self.machine.memory.set_long(self.throw_information + 12, types);
    }

    pub fn memory(&mut self) -> &mut Memory {
        &mut self.machine.memory
    }

    /// 0 で埋めたメモリーを割り当てる。足りなければ 0。
    pub fn allocate(&mut self, size: u32) -> u32 {
        let address = self.heap.allocate(&mut self.machine.memory, size).unwrap_or(0);
        if let Some(bytes) = self.memory().slice_mut(address, size) {
            bytes.fill(0);
        }
        address
    }

    /// 中身を引き継いで、大きさを変える。足りなければ 0 で、元のものは残る。
    pub fn reallocate(&mut self, old: u32, size: u32) -> u32 {
        let new = self.allocate(size);
        if old != 0 && new != 0 {
            let kept = Heap::size(&self.machine.memory, old).min(size);
            self.memory().copy(old, new, kept);
            self.release(old);
        }
        new
    }

    pub fn release(&mut self, address: u32) {
        self.heap.release(&self.machine.memory, address);
    }

    fn add_host(&mut self, name: &str, cleanup: Cleanup, function: Option<SharedFunction>) -> u32 {
        let address = FIRST_FUNCTION + self.hosts.len() as u32;
        self.hosts.push(Host {
            name: name.into(),
            argument_size: signature::argument_size(name),
            cleanup,
            function,
        });
        address
    }

    /// 引数を呼ばれた側が片付ける、普通の関数を加える。
    pub fn add_function(
        &mut self,
        name: &str,
        function: impl Fn(&mut Arguments) -> Result<u64> + 'static,
    ) -> u32 {
        let address = self.add_host(name, Cleanup::Function, Some(Rc::new(function)));
        self.names.insert(name.into(), address);
        address
    }

    pub fn find_function(&self, name: &str) -> Option<u32> {
        self.names.get(name).copied()
    }

    /// `find_function` で探せるように、アドレスに名前を付ける。
    pub fn set_named_address(&mut self, name: &str, address: u32) {
        self.names.insert(name.into(), address);
    }

    /// 関数のアドレス。なければ、呼ばれたときに例外になるものを返す。
    pub fn function(&mut self, name: &str) -> u32 {
        self.find_function(name).unwrap_or_else(|| {
            let address = self.add_host(name, Cleanup::Function, None);
            self.names.insert(name.into(), address);
            address
        })
    }

    /// 仮想関数の表を作る。
    pub fn table(&mut self, name: &str, cleanup: Cleanup, functions: &[HostFunction]) -> u32 {
        let table = self.allocate(functions.len() as u32 * 4);
        for (index, function) in (0..).zip(functions) {
            let address = self.add_host(&format!("{name}[{index}]"), cleanup, Some(Rc::new(*function)));
            self.memory().set_long(table + index * 4, address);
        }
        table
    }

    /// アドレスを、DLL の名前と、その中の位置で表す。
    fn place(&self, address: u32) -> String {
        let module = self.modules.iter().find(|module| module.range.contains(&address));
        module.map_or_else(
            || format!("{address:#x}"),
            |module| format!("{}+{:#x}", module.name, address - module.range.start),
        )
    }
}

/// 関数に渡された引数を、前から順に読む。
pub struct Arguments {
    next: u32,
}

impl Arguments {
    pub fn long(&mut self) -> u32 {
        let value = with(|runtime| runtime.machine.memory.long(self.next));
        self.next += 4;
        value
    }

    pub fn int(&mut self) -> i32 {
        self.long() as i32
    }

    /// 真偽の値は、下の 1 バイトだけが使われる。
    pub fn flag(&mut self) -> bool {
        self.long() & 0xff != 0
    }

    pub fn quad(&mut self) -> u64 {
        u64::from(self.long()) | u64::from(self.long()) << 32
    }

    pub fn real(&mut self) -> f64 {
        f64::from_bits(self.quad())
    }
}

/// 小数を、関数の値として返す。
pub fn return_real(value: f64) -> Result<u64> {
    with(|runtime| runtime.machine.set_real_result(value));
    Ok(0)
}

/// DLL の関数を呼ぶ。値は、下の 32 ビットが `eax`、上が `edx`。
pub fn call(address: u32, arguments: &[u32]) -> Result<u64> {
    let saved = with(|runtime| {
        runtime.depth += 1;
        let machine = &mut runtime.machine;
        let saved = machine.registers;
        let thread = saved.thread_area;
        let previous = machine.memory.long(thread);
        machine.push(BOUNDARY);
        machine.push(previous);
        let registration = machine.register(ESP);
        machine.memory.set_long(thread, registration);
        arguments
            .iter()
            .rev()
            .for_each(|argument| machine.push(*argument));
        machine.push(RETURN);
        machine.registers.next = address;
        (saved, previous)
    });
    with(Runtime::enter_frame);
    let result = drive();
    with(Runtime::leave_frame);
    let is_finished = with(|runtime| {
        runtime.depth -= 1;
        let (registers, previous) = saved;
        runtime.machine.registers = registers;
        runtime.machine.memory.set_long(registers.thread_area, previous);
        runtime.depth == 0
    });
    if is_finished {
        return state::<LentPixels>().finish().and(result);
    }
    result
}

/// 仮想関数を呼ぶ。`this` は、最初の引数として渡す。
pub fn call_virtual(this: u32, index: u32, arguments: &[u32]) -> Result<u64> {
    let function = with(|runtime| {
        let table = runtime.machine.memory.long(this);
        runtime.machine.memory.long(table.wrapping_add(index * 4))
    });
    call(function, &[&[this], arguments].concat())
}

fn drive() -> Result<u64> {
    loop {
        let exit = with(|runtime| runtime.machine.run());
        match exit {
            Exit::Host(RETURN) => {
                if !with(Runtime::can_return) {
                    with(Runtime::schedule)?;
                    continue;
                }
                return Ok(with(|runtime| {
                    let machine = &runtime.machine;
                    u64::from(machine.register(EDX)) << 32 | u64::from(machine.register(EAX))
                }));
            }
            Exit::Host(BOUNDARY) => {
                let [record, frame] = with(|runtime| {
                    let top = runtime.machine.register(ESP);
                    [4, 8].map(|offset| runtime.machine.memory.long(top + offset))
                });
                if with(|runtime| runtime.machine.memory.long(record + 4)) & UNWINDING != 0 {
                    const CONTINUE_SEARCH: u64 = 1;
                    with(|runtime| runtime.finish_function(CONTINUE_SEARCH, 0));
                    continue;
                }
                let error = with(|runtime| runtime.take_error(record));
                let unwind = with(|runtime| runtime.function("RtlUnwind"));
                // 後始末の途中の例外は、元の例外を優先して捨てる。
                let _ = call(unwind, &[frame, 0, record, 0]);
                return Err(error);
            }
            Exit::Host(THREAD_EXIT) => with(|runtime| {
                let code = runtime.machine.register(EAX);
                runtime.finish_thread(code);
                runtime.schedule()
            })?,
            Exit::Yield => with(Runtime::schedule)?,
            Exit::Host(UNHANDLED) => return Err(Error::message("DLL の例外を処理できませんでした")),
            Exit::Host(address) => run_host(address)?,
            Exit::Fault { address, block } => {
                return Err(Error::message(with(|runtime| {
                    let place = runtime.place(block);
                    format!("DLL がメモリーの範囲の外 ({address:#x}) を使いました ({place})")
                })));
            }
            Exit::Unsupported(address) => {
                return Err(Error::message(with(|runtime| {
                    let bytes = runtime
                        .machine
                        .memory
                        .slice(address, 8)
                        .unwrap_or_default()
                        .to_vec();
                    let place = runtime.place(address);
                    format!("DLL の命令 {bytes:02x?} には対応していません ({place})")
                })));
            }
            Exit::Lost(address) => {
                return Err(Error::message(with(|runtime| {
                    format!("DLL が命令のない場所へ進みました ({})", runtime.place(address))
                })));
            }
        }
    }
}

fn run_host(address: u32) -> Result<()> {
    let (function, cleanup, argument_size, start) = with(|runtime| {
        let start = runtime.machine.register(ESP) + 4;
        let host = runtime.hosts.get((address - FIRST_FUNCTION) as usize);
        let host = host.ok_or_else(|| Error::message("DLL が不正な関数を呼び出しました"))?;
        let function = host
            .function
            .clone()
            .ok_or_else(|| Error::message(format!("DLL の使う関数 {} には対応していません", host.name)));
        Ok::<_, Error>((function, host.cleanup, host.argument_size, start))
    })?;
    let mut arguments = Arguments { next: start };
    let result = function.and_then(|function| function(&mut arguments));
    // 待つ関数は、戻らずに他のスレッドへ切り替える。戻ってきたら、もう一度呼ぶ。
    if with(|runtime| std::mem::take(&mut runtime.is_blocked) || runtime.threads.is_finished()) {
        return with(Runtime::schedule);
    }
    match result {
        Ok(value) => {
            let size = match cleanup {
                Cleanup::Function => argument_size.unwrap_or(arguments.next - start),
                Cleanup::Caller => 0,
            };
            with(|runtime| runtime.finish_function(value, size));
        }
        Err(error) => with(|runtime| runtime.raise_error(error)),
    }
    Ok(())
}

impl Runtime {
    /// 呼んでいる関数を、`wait` がかなった後で呼び直す。
    pub fn block(&mut self, wait: Wait) {
        self.threads.wait(wait);
        self.is_blocked = true;
    }

    fn finish_function(&mut self, value: u64, argument_size: u32) {
        let machine = &mut self.machine;
        machine.registers.next = machine.pop();
        machine.set_register(ESP, machine.register(ESP) + argument_size);
        machine.set_register(EAX, value as u32);
        machine.set_register(EDX, (value >> 32) as u32);
    }

    /// 呼び出した DLL の関数に、C++ の例外を投げる。
    fn raise_error(&mut self, error: Error) {
        let object = self.allocate(16);
        self.errors.push_back((object, error));
        if self.errors.len() > KEPT_ERRORS
            && let Some((object, _)) = self.errors.pop_front()
        {
            self.release(object);
        }
        let parameters = self.allocate(12);
        for (index, value) in (0..).zip([CPP_MAGIC, object, self.throw_information]) {
            self.memory().set_long(parameters + index * 4, value);
        }
        let machine = &mut self.machine;
        let caller = machine.pop();
        for value in [parameters, 3, NON_CONTINUABLE, CPP_EXCEPTION, caller] {
            machine.push(value);
        }
        machine.registers.next = self.raise;
    }

    /// DLL から出てきた例外を、Rust のものに直す。
    fn take_error(&mut self, record: u32) -> Error {
        let memory = &self.machine.memory;
        let code = memory.long(record);
        if code != CPP_EXCEPTION {
            return Error::message(format!("DLL で例外 {code:#x} が起きました"));
        }
        let object = memory.long(record + 24);
        let known = self.errors.iter().rev();
        // 対象のないものは、受け取った例外を投げ直している。
        let known = known.filter(|(known, _)| *known == object || object == 0);
        if let Some((_, error)) = known.into_iter().next() {
            return error.clone();
        }
        let information = memory.long(record + 28);
        let types = memory.long(information.wrapping_add(12));
        let descriptor = memory.long(memory.long(types.wrapping_add(4)).wrapping_add(4));
        let name = String::from_utf8_lossy(&memory.narrow_text(descriptor.wrapping_add(8))).into_owned();
        let count = memory.long(types).min(8);
        let is_standard = (1..=count).any(|index| {
            let descriptor = memory.long(memory.long(types + index * 4).wrapping_add(4));
            memory.narrow_text(descriptor.wrapping_add(8)) == b".?AVexception@std@@"
        });
        let text = memory.long(object.wrapping_add(4));
        let detail = if is_standard && text != 0 {
            String::from_utf8_lossy(&memory.narrow_text(text)).into_owned()
        } else {
            name
        };
        memory.take_fault();
        Error::message(format!("DLL で例外が起きました: {detail}"))
    }
}
