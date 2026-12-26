//! 機械語を作れない環境で使う。

use super::Function;
use crate::code::Code;

pub struct Compiler;

impl Compiler {
    pub fn new() -> Option<Self> {
        None
    }

    pub fn compile(&mut self, _code: &Code, _entry: u32) -> Option<Function> {
        None
    }
}
