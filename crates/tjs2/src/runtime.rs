//! スクリプト全体で共有する状態。処理系はスレッドごとに 1 つある。

use std::{cell::RefCell, rc::Rc};

use crate::{Error, Object, Result, Str, Value, bytecode, classes, code::Code, compiler, structure};

/// 処理系がファイルを読み書きするための窓口。
pub trait Host {
    fn read_text(&self, name: &str, mode: &str) -> Result<Vec<u16>>;
    fn read_binary(&self, name: &str) -> Result<Vec<u8>>;
    fn write_text(&self, name: &str, mode: &str, text: &[u16]) -> Result<()>;
    fn write_binary(&self, name: &str, mode: &str, bytes: &[u8]) -> Result<()>;
}

struct Runtime {
    global: Object,
    array: Object,
}

thread_local! {
    static RUNTIME: RefCell<Option<Runtime>> = const { RefCell::new(None) };
    static HOST: RefCell<Option<Rc<dyn Host>>> = const { RefCell::new(None) };
    /// 実行中の関数。外側のものほど前にある。
    static CALLS: RefCell<Vec<Rc<Code>>> = const { RefCell::new(Vec::new()) };
}

/// 標準のクラスを備えた、新しい処理系を用意する。
pub fn initialize() {
    let global = Object::plain();
    let array = classes::array::register(&global);
    let previous = RUNTIME.replace(Some(Runtime {
        global: global.clone(),
        array,
    }));
    drop(previous);
    classes::register(&global);
}

/// 処理系を使える状態か。スレッドの後始末の間は使えない。
pub fn is_running() -> bool {
    RUNTIME
        .try_with(|runtime| runtime.try_borrow().is_ok_and(|runtime| runtime.is_some()))
        .unwrap_or(false)
}

pub fn global() -> Object {
    RUNTIME.with_borrow(|runtime| {
        runtime
            .as_ref()
            .expect("処理系が初期化されていません")
            .global
            .clone()
    })
}

pub fn array_class() -> Object {
    RUNTIME.with_borrow(|runtime| {
        runtime
            .as_ref()
            .expect("処理系が初期化されていません")
            .array
            .clone()
    })
}

pub fn set_host(host: Rc<dyn Host>) {
    HOST.replace(Some(host));
}

pub fn host() -> Result<Rc<dyn Host>> {
    HOST.with_borrow(Clone::clone)
        .ok_or_else(|| Error::message("ファイルを扱う準備ができていません"))
}

pub struct CallGuard;

impl Drop for CallGuard {
    fn drop(&mut self) {
        let finished = CALLS.with_borrow_mut(Vec::pop);
        drop(finished);
    }
}

pub fn enter_call(code: &Rc<Code>, limit: usize) -> Result<CallGuard> {
    CALLS.with_borrow_mut(|calls| {
        if calls.len() >= limit {
            return Err(Error::message("関数の呼び出しが深すぎます"));
        }
        calls.push(code.clone());
        Ok(CallGuard)
    })
}

/// 実行中の関数を、内側から順に並べたもの。`limit` が 0 ならすべて。
pub fn trace(limit: usize) -> String {
    let limit = if limit == 0 { usize::MAX } else { limit };
    CALLS.with_borrow(|calls| {
        calls
            .iter()
            .rev()
            .take(limit)
            .map(|code| code.describe(0))
            .collect::<Vec<_>>()
            .join(" <-- ")
    })
}

/// 呼び出しの深さ。0 なら、スクリプトは動いていない。
pub fn call_depth() -> usize {
    CALLS.with_borrow(Vec::len)
}

/// 式を計算する。値のいらない場面では `property` などの文も渡されるので、式でなければ文として実行する。
pub fn evaluate(source: &Str, name: &str, this: Option<&Object>) -> Result<Value> {
    evaluate_from(source, name, 0, this)
}

/// `lines_before` は、`source` が別のファイルの途中にあるときの、前にある行の数。
pub fn evaluate_from(source: &Str, name: &str, lines_before: usize, this: Option<&Object>) -> Result<Value> {
    if source.is_empty() {
        return Ok(Value::Void);
    }
    let compiled = compiler::compile_expression(source.units(), name, lines_before).or_else(|error| {
        let statement: Vec<u16> = source
            .units()
            .iter()
            .copied()
            .chain("\n;".encode_utf16())
            .collect();
        compiler::compile(&statement, name, lines_before).map_err(|_| error)
    })?;
    compiled.invoke(&[], this)
}

/// スクリプトを実行する。
pub fn execute(source: &[u16], name: &str, this: Option<&Object>) -> Result<Value> {
    execute_from(source, name, 0, this)
}

pub fn execute_from(source: &[u16], name: &str, lines_before: usize, this: Option<&Object>) -> Result<Value> {
    compiler::compile(source, name, lines_before)?.invoke(&[], this)
}

pub fn compile(source: &[u16], name: &str) -> Result<Object> {
    compiler::compile(source, name, 0)
}

pub fn compile_expression(source: &[u16], name: &str) -> Result<Object> {
    compiler::compile_expression(source, name, 0)
}

/// コンパイル済みスクリプトを読み込む。違う形式なら `None`。
pub fn load_program(bytes: &[u8], name: &str) -> Result<Option<Object>> {
    if !bytes.starts_with(bytecode::SIGNATURE) {
        return Ok(None);
    }
    bytecode::load(bytes, name)
}

/// 構造を保存したファイルを読む。
pub fn load_structure(name: &str, mode: &str) -> Result<Value> {
    let host = host()?;
    let bytes = host.read_binary(name)?;
    if let Some(value) = structure::read_binary(&bytes)? {
        return Ok(value);
    }
    if let Some(program) = load_program(&bytes, name)? {
        return program.invoke(&[], None);
    }
    let text = host.read_text(name, mode)?;
    evaluate(&Str::from_units(text), name, None)
}
