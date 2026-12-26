//! コンパイルした命令列。

use std::{cell::RefCell, rc::Rc};

use crate::{Object, Str, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CodeKind {
    TopLevel,
    Function,
    ExprFunction,
    Property,
    Setter,
    Getter,
    Class,
    SuperClassGetter,
}

/// 実行位置を行番号に直すための、スクリプトの情報。
pub struct Script {
    pub name: String,
    /// 各行の先頭位置。
    pub line_starts: Vec<u32>,
    /// 別のファイルの途中にあるときの、前にある行の数。
    pub lines_before: usize,
}

impl Script {
    /// 行番号。1 から数える。
    pub fn line_at(&self, position: u32) -> usize {
        self.line_starts
            .partition_point(|&start| start <= position)
            .max(1)
            + self.lines_before
    }
}

/// 関数やクラス 1 つ分の、VM が実行する命令列。
pub struct Code {
    pub name: Str,
    pub kind: CodeKind,
    pub class_name: Option<Str>,
    pub code: Box<[i32]>,
    pub data: Box<[Value]>,
    /// 負の番号のレジスターの数。
    pub variables: usize,
    /// 正の番号のレジスターの数。
    pub frames: usize,
    pub args: usize,
    /// 余った引数を配列にまとめて受け取る引数の番号。
    pub rest_arg: Option<usize>,
    /// 名前のない `*` が始まる引数の番号。
    pub unnamed_rest: usize,
    pub setter: RefCell<Option<Object>>,
    pub getter: RefCell<Option<Object>>,
    pub super_getter: RefCell<Option<Object>>,
    /// `super_getter` のうち、それぞれの基底クラスを返す命令の位置。
    pub super_positions: Vec<usize>,
    /// 命令とスクリプトの位置の組。
    pub positions: Vec<(u32, u32)>,
    pub script: Rc<Script>,
}

impl Code {
    pub fn is_class(&self) -> bool {
        self.kind == CodeKind::Class
    }

    pub fn is_property(&self) -> bool {
        self.kind == CodeKind::Property
    }

    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            CodeKind::Class => "Class",
            CodeKind::Property => "Property",
            _ => "Function",
        }
    }

    /// エラー表示用の「ファイル名(行) [関数名]」。
    pub fn describe(&self, at: usize) -> String {
        let index = self.positions.partition_point(|&(code, _)| code as usize <= at);
        let source = index.checked_sub(1).map_or(0, |index| self.positions[index].1);
        let class = self
            .class_name
            .as_ref()
            .map_or_else(String::new, |name| format!("{name}."));
        if self.script.line_starts.is_empty() {
            return format!("{}(+{source}) [{class}{}]", self.script.name, self.name);
        }
        let line = self.script.line_at(source);
        format!("{}({line}) [{class}{}]", self.script.name, self.name)
    }
}
