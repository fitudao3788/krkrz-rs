//! 構文木。

use std::rc::Rc;

use crate::{Str, Value};

pub struct Expr {
    pub position: u32,
    pub kind: ExprKind,
}

pub type Node = Box<Expr>;

pub enum ExprKind {
    Constant(Value),
    Symbol(Str),
    This,
    Super,
    Global,
    Void,
    RegExp(Str),
    Function(Rc<Function>),
    Array(Vec<Option<Expr>>),
    Dictionary(Vec<(Expr, Expr)>),
    /// 2 つの値から新しい値を作る演算。`i32` は命令の番号。
    Binary(i32, Node, Node),
    /// 比較の命令と、結果を反転するかどうか。
    Compare(i32, bool, Node, Node),
    And(Node, Node),
    Or(Node, Node),
    Not(Node),
    /// 値を直接置き換える演算。
    Unary(i32, Node),
    InstanceOf(Node, Node),
    InContextOf(Node, Node),
    Conditional(Node, Node, Node),
    Comma(Node, Node),
    /// `文 if 条件`
    When(Node, Node),
    Swap(Node, Node),
    Assign(Node, Node),
    Modify(i32, Node, Node),
    /// `++` と `--`。最後は、変更する前の値を返すかどうか。
    Step(i32, Node, bool),
    Delete(Node),
    TypeOf(Node),
    Eval(Node),
    New(Node, Arguments),
    Call(Node, Arguments),
    Member(Node, Str),
    WithMember(Str),
    Index(Node, Node),
    /// `&` プロパティそのものを扱う。
    IgnoreProperty(Node),
    /// `*` プロパティの中身を扱う。
    Property(Node),
}

pub enum Arguments {
    /// `...` 呼び出し元の引数をそのまま渡す。
    PassThrough,
    List(Vec<Argument>),
}

pub enum Argument {
    Omitted,
    Value(Expr),
    Expand(Expr),
    ExpandUnnamed,
}

pub struct Function {
    pub position: u32,
    pub name: Str,
    pub args: Vec<(Str, Option<Expr>)>,
    pub rest: Option<Str>,
    pub body: Vec<Stmt>,
}

pub struct Property {
    pub name: Str,
    pub setter: Option<Function>,
    pub getter: Option<Function>,
}

pub struct Class {
    pub position: u32,
    pub name: Str,
    pub bases: Vec<Expr>,
    pub body: Vec<Stmt>,
}

pub struct Stmt {
    pub position: u32,
    pub kind: StmtKind,
}

pub enum StmtKind {
    Empty,
    Expr(Expr),
    Block(Vec<Stmt>),
    Var(Vec<(Str, Option<Expr>)>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    For(Option<Box<Stmt>>, Option<Expr>, Option<Expr>, Box<Stmt>),
    Switch(Expr, Vec<Stmt>),
    /// `switch` の直下に置く。`None` は `default`。
    Case(Option<Expr>),
    With(Expr, Box<Stmt>),
    Try(Box<Stmt>, Option<Str>, Box<Stmt>),
    Throw(Expr),
    Return(Option<Expr>),
    Break,
    Continue,
    Function(Rc<Function>),
    Property(Rc<Property>),
    Class(Rc<Class>),
}
