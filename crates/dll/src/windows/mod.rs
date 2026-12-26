//! DLL が使う Windows の関数。C++ の標準ライブラリーの初期化と、メモリーと文字の扱いに要る分だけを備える。

mod files;
mod memory;
mod message;
mod process;
pub mod stream;
mod synchronize;
mod text;
mod threads;

use std::cell::Cell;

use krkrz_tjs2::Result;

use crate::runtime::{Runtime, state};

pub use stream::{
    create as create_stream, read_to_end as read_stream, release_reference as release_stream,
    retain as retain_stream, write_all as write_stream,
};

pub fn register(runtime: &mut Runtime) {
    let groups = [
        memory::FUNCTIONS,
        message::FUNCTIONS,
        process::FUNCTIONS,
        synchronize::FUNCTIONS,
        threads::FUNCTIONS,
        text::FUNCTIONS,
        files::FUNCTIONS,
        stream::FUNCTIONS,
    ];
    for (name, function) in groups.into_iter().flatten() {
        runtime.add_function(name, *function);
    }
}

const TRUE: u64 = 1;
const FALSE: u64 = 0;

#[derive(Default)]
struct LastError(Cell<u32>);

/// 失敗の理由を残し、`value` を返す。
fn fail(code: u32, value: u64) -> Result<u64> {
    state::<LastError>().0.set(code);
    Ok(value)
}
