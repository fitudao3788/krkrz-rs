//! 吉里吉里のスクリプト言語 TJS2 の処理系。

// Android 向けの clippy は、`const` で書いた `thread_local!` を見分けられない。
#![cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]
#![recursion_limit = "256"]

mod ast;
mod bytecode;
mod bytecode_writer;
mod class;
mod classes;
mod code;
mod compiler;
mod disassembler;
mod error;
mod format;
mod lexer;
mod number;
mod object;
mod opcode;
mod pack;
mod parser;
mod runtime;
mod string;
mod string_methods;
mod structure;
mod value;
mod vm;

pub use bytecode_writer::write as write_program;
pub use class::ClassBuilder;
pub use classes::{
    date::{from_timestamp_ms, local_time},
    random::{fix_random, shared_real as random},
    regexp::RegExp,
};
pub use code::{Code, CodeKind};
pub use disassembler::disassemble;
pub use error::{Error, Result, Thrown};
pub use format::format_string;
pub use lexer::define as define_condition;
pub use object::{Call, Foreign, Kind, Native, NativeClass, NativeFn, Object, WeakObject, call_value, flag};
pub use runtime::{
    Host, call_depth, compile, compile_expression, evaluate, evaluate_from, execute, execute_from, global,
    initialize, load_program, load_structure, set_host, trace,
};
pub use string::{Str, StrMap};
pub use structure::{assign_structure, to_expression};
pub use value::{FromValue, Value};
pub use vm::set_argument;
