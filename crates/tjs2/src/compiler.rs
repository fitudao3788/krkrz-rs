//! 構文木を VM の命令列に変える。

use std::{cell::RefCell, rc::Rc};

use crate::{
    Error, Object, Result, Str, Value,
    ast::*,
    code::{Code, CodeKind, Script},
    lexer,
    object::Kind,
    opcode::*,
    parser::Parser,
};

const VOID: i32 = 0;
const THIS: i32 = -1;
const SCOPE: i32 = -2;
const FIRST_VARIABLE: i32 = -3;

/// `lines_before` は、`source` が別のファイルの途中にあるときの、前にある行の数。
pub fn compile(source: &[u16], name: &str, lines_before: usize) -> Result<Object> {
    let mut parser = Parser::new(source);
    let script = Rc::new(Script {
        name: name.into(),
        line_starts: lexer::line_starts(source),
        lines_before,
    });
    let program = parser
        .program()
        .map_err(|error| locate(error, &script, parser.position()))?;
    let mut generator = Generator::new("global".into(), CodeKind::TopLevel, None, None, script.clone());
    generator
        .statements(&program)
        .map_err(|error| locate(error, &script, generator.position))?;
    Ok(generator.finish())
}

/// 式の値を返す命令列にする。
pub fn compile_expression(source: &[u16], name: &str, lines_before: usize) -> Result<Object> {
    let mut parser = Parser::new(source);
    let script = Rc::new(Script {
        name: name.into(),
        line_starts: lexer::line_starts(source),
        lines_before,
    });
    let expression = parser
        .expression()
        .map_err(|error| locate(error, &script, parser.position()))?;
    let mut generator = Generator::new("global".into(), CodeKind::TopLevel, None, None, script.clone());
    generator
        .result(&expression)
        .map_err(|error| locate(error, &script, generator.position))?;
    Ok(generator.finish())
}

fn locate(error: Error, script: &Script, position: u32) -> Error {
    let line = script.line_at(position);
    Error::message(format!("{} ({}, {line} 行目)", error, script.name))
}

enum Nest {
    /// 繰り返しと `switch`。`break` と `continue` の飛び先を後で埋める。
    Loop {
        breaks: Vec<usize>,
        continues: Option<Vec<usize>>,
    },
    With(i32),
    Try,
}

/// 書き込める場所。
enum Place {
    Local(i32),
    Member {
        object: i32,
        name: i32,
        direct: bool,
    },
    /// プロパティそのものを読み書きする。
    Raw {
        object: i32,
        name: i32,
        direct: bool,
    },
    Property(i32),
}

struct Generator<'a> {
    name: Str,
    kind: CodeKind,
    class_name: Option<Str>,
    /// `super` が指す式。
    base: Option<&'a Expr>,
    script: Rc<Script>,
    object_members: Vec<(Str, Object)>,
    code: Vec<i32>,
    data: Vec<Value>,
    positions: Vec<(u32, u32)>,
    position: u32,
    /// ブロックごとの、変数名とその番号。
    scopes: Vec<Vec<(Str, i32)>>,
    variable_count: i32,
    max_variables: i32,
    /// 次に使える一時レジスター。
    frame: i32,
    max_frame: i32,
    nests: Vec<Nest>,
    /// `super` を展開している間は、変数を無視して `global` から探す。
    global_only: bool,
    args: usize,
    rest_arg: Option<usize>,
    unnamed_rest: usize,
    getter: Option<Object>,
    setter: Option<Object>,
    super_getter: Option<Object>,
    super_positions: Vec<usize>,
    /// 先頭で登録する関数やクラス。最後は `this` を結びつけるかどうか。
    hoisted: Vec<(Str, Object, bool)>,
}

impl<'a> Generator<'a> {
    fn new(
        name: Str,
        kind: CodeKind,
        class_name: Option<Str>,
        base: Option<&'a Expr>,
        script: Rc<Script>,
    ) -> Self {
        Self {
            name,
            kind,
            class_name,
            base,
            script,
            object_members: Vec::new(),
            code: Vec::new(),
            data: Vec::new(),
            positions: Vec::new(),
            position: 0,
            scopes: Vec::new(),
            variable_count: 0,
            max_variables: 0,
            frame: 1,
            max_frame: 1,
            nests: Vec::new(),
            global_only: false,
            args: 0,
            rest_arg: None,
            unnamed_rest: 0,
            getter: None,
            setter: None,
            super_getter: None,
            super_positions: Vec::new(),
            hoisted: Vec::new(),
        }
    }

    fn finish(mut self) -> Object {
        if self.kind != CodeKind::SuperClassGetter {
            self.emit(&[SRV, VOID]);
            self.emit(&[RET]);
        }
        let mut prologue = Vec::new();
        for (name, object, binds) in std::mem::take(&mut self.hoisted) {
            let function = self.constant(Value::bound(object, None));
            let name = self.constant(name.into());
            prologue.extend([CONST, 1, function]);
            if binds {
                prologue.extend([CHGTHIS, 1, THIS]);
            }
            prologue.extend([SPDS, THIS, name, 1, CL, 1]);
        }
        // 相対位置で飛ぶので、先頭に足しても飛び先は変わらない。
        for (code, _) in &mut self.positions {
            *code += prologue.len() as u32;
        }
        prologue.append(&mut self.code);
        let code = Code {
            name: self.name,
            kind: self.kind,
            class_name: self.class_name,
            code: prologue.into(),
            data: self.data.into(),
            variables: self.max_variables as usize + 2,
            frames: self.max_frame as usize + 1,
            args: self.args,
            rest_arg: self.rest_arg,
            unnamed_rest: self.unnamed_rest,
            setter: RefCell::new(self.setter),
            getter: RefCell::new(self.getter),
            super_getter: RefCell::new(self.super_getter),
            super_positions: self.super_positions,
            positions: self.positions,
            script: self.script,
        };
        let object = Object::new(Kind::Code(Rc::new(code)));
        for (name, member) in self.object_members {
            object.put(name, Value::bound(member, None), 0);
        }
        object
    }

    fn emit(&mut self, words: &[i32]) {
        if self
            .positions
            .last()
            .is_none_or(|&(_, position)| position != self.position)
        {
            self.positions.push((self.code.len() as u32, self.position));
        }
        self.code.extend(words);
    }

    fn constant(&mut self, value: Value) -> i32 {
        let is_shared = |data: &Value| !matches!(value, Value::Object(..)) && data.identical(&value);
        let is_shared = |data: &Value| {
            is_shared(data)
                && !matches!((data, &value), (Value::Real(a), Value::Real(b)) if a.to_bits() != b.to_bits())
        };
        if let Some(index) = self.data.iter().position(is_shared) {
            return index as i32;
        }
        self.data.push(value);
        self.data.len() as i32 - 1
    }

    /// 飛び先が未定の分岐を置き、後で `land` に渡す位置を返す。
    fn branch(&mut self, operation: i32) -> usize {
        self.emit(&[operation, 0]);
        self.code.len() - 2
    }

    /// `branch` の飛び先を現在の位置にする。
    fn land(&mut self, at: usize) {
        self.code[at + 1] = (self.code.len() - at) as i32;
    }

    fn jump_back(&mut self, operation: i32, target: usize) {
        let offset = target as i32 - self.code.len() as i32;
        self.emit(&[operation, offset]);
    }

    fn temporary(&mut self) -> i32 {
        let register = self.frame;
        self.frame += 1;
        self.max_frame = self.max_frame.max(register);
        register
    }

    fn find_variable(&self, name: &Str) -> Option<i32> {
        if self.global_only {
            return None;
        }
        let mut scopes = self.scopes.iter().rev();
        scopes
            .find_map(|scope| scope.iter().find(|(variable, _)| variable == name))
            .map(|&(_, register)| register)
    }

    fn add_variable(&mut self, name: &Str) -> i32 {
        let scope = self.scopes.last_mut().expect("変数はブロックの中だけに置く");
        if let Some((_, register)) = scope.iter().find(|(variable, _)| variable == name) {
            return *register;
        }
        let register = FIRST_VARIABLE - self.variable_count;
        scope.push((name.clone(), register));
        self.variable_count += 1;
        self.max_variables = self.max_variables.max(self.variable_count);
        register
    }

    fn scoped(&mut self, operation: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let count = self.variable_count;
        self.scopes.push(Vec::new());
        let result = operation(self);
        self.scopes.pop();
        self.variable_count = count;
        result
    }

    /// 現在の位置の `var` が、レジスターではなく `this` のメンバーになるか。
    fn declares_members(&self) -> bool {
        self.scopes.len() < if self.kind == CodeKind::Class { 2 } else { 1 }
    }

    fn declare(&mut self, name: &Str, value: i32) {
        if self.declares_members() {
            let name = self.constant(name.clone().into());
            self.emit(&[SPDS, THIS, name, value]);
        } else {
            let register = self.add_variable(name);
            if value == VOID {
                self.emit(&[CL, register]);
            } else {
                self.emit(&[CP, register, value]);
            }
        }
    }

    fn statements(&mut self, statements: &'a [Stmt]) -> Result<()> {
        statements
            .iter()
            .try_for_each(|statement| self.statement(statement))
    }

    /// 一時レジスターを文ごとに使い回す。
    fn statement(&mut self, statement: &'a Stmt) -> Result<()> {
        self.position = statement.position;
        let frame = self.frame;
        let result = self.statement_body(statement);
        self.frame = frame;
        result
    }

    fn statement_body(&mut self, statement: &'a Stmt) -> Result<()> {
        match &statement.kind {
            StmtKind::Empty => {}
            StmtKind::Expr(expression) => self.effect(expression)?,
            StmtKind::Block(body) => self.scoped(|this| this.statements(body))?,
            StmtKind::Var(variables) => {
                for (name, value) in variables {
                    let frame = self.frame;
                    let value = value.as_ref().map_or(Ok(VOID), |value| self.value(value))?;
                    self.declare(name, value);
                    self.frame = frame;
                }
            }
            StmtKind::If(condition, then, otherwise) => {
                let skip = self.branch_unless(condition)?;
                self.statement(then)?;
                if let Some(otherwise) = otherwise {
                    let end = self.branch(JMP);
                    self.land(skip);
                    self.statement(otherwise)?;
                    self.land(end);
                } else {
                    self.land(skip);
                }
            }
            StmtKind::While(condition, body) => {
                let start = self.code.len();
                let exit = self.branch_unless(condition)?;
                self.nests.push(Nest::Loop {
                    breaks: vec![exit],
                    continues: Some(Vec::new()),
                });
                self.statement(body)?;
                self.end_continues();
                self.jump_back(JMP, start);
                self.end_loop();
            }
            StmtKind::DoWhile(body, condition) => {
                let start = self.code.len();
                self.nests.push(Nest::Loop {
                    breaks: Vec::new(),
                    continues: Some(Vec::new()),
                });
                self.statement(body)?;
                self.end_continues();
                let inverted = self.test(condition)?;
                self.jump_back(if inverted { JNF } else { JF }, start);
                self.end_loop();
            }
            StmtKind::For(first, condition, next, body) => self.scoped(|this| {
                if let Some(first) = first {
                    this.statement(first)?;
                }
                let start = this.code.len();
                let exit = condition
                    .as_ref()
                    .map(|condition| this.branch_unless(condition))
                    .transpose()?;
                this.nests.push(Nest::Loop {
                    breaks: exit.into_iter().collect(),
                    continues: Some(Vec::new()),
                });
                this.statement(body)?;
                this.end_continues();
                if let Some(next) = next {
                    this.effect(next)?;
                }
                this.jump_back(JMP, start);
                this.end_loop();
                Ok(())
            })?,
            StmtKind::Switch(value, body) => self.switch(value, body)?,
            StmtKind::Case(_) => {
                return Err(Error::message("case または default をここに置くことはできません"));
            }
            StmtKind::With(object, body) => {
                let register = self.temporary();
                let value = self.value(object)?;
                self.emit(&[CP, register, value]);
                self.frame = register + 1;
                self.nests.push(Nest::With(register));
                self.scoped(|this| this.statement(body))?;
                self.nests.pop();
            }
            StmtKind::Try(body, name, handler) => {
                let exception = self.temporary();
                self.emit(&[ENTRY, 0, exception]);
                let entry = self.code.len() - 3;
                self.nests.push(Nest::Try);
                self.statement(body)?;
                self.nests.pop();
                self.emit(&[EXTRY]);
                let end = self.branch(JMP);
                self.land(entry);
                match name {
                    Some(name) => self.scoped(|this| {
                        let variable = this.add_variable(name);
                        this.emit(&[CP, variable, exception]);
                        this.statement(handler)
                    })?,
                    None => self.statement(handler)?,
                }
                self.land(end);
            }
            StmtKind::Throw(value) => {
                let value = self.value(value)?;
                self.emit(&[THROW, value]);
            }
            StmtKind::Return(value) => match value {
                Some(value) => self.result(value)?,
                None => {
                    self.emit(&[SRV, VOID]);
                    self.emit(&[RET]);
                }
            },
            StmtKind::Break => self.leave(false)?,
            StmtKind::Continue => self.leave(true)?,
            StmtKind::Function(function) => {
                let object = self.function(function, CodeKind::Function)?;
                self.register(&function.name, object, true);
            }
            StmtKind::Property(property) => {
                let mut generator = self.child(property.name.clone(), CodeKind::Property);
                if let Some(setter) = &property.setter {
                    generator.setter = Some(self.function(setter, CodeKind::Setter)?);
                }
                if let Some(getter) = &property.getter {
                    generator.getter = Some(self.function(getter, CodeKind::Getter)?);
                }
                let object = generator.finish();
                self.register(&property.name, object, true);
            }
            StmtKind::Class(class) => {
                let object = self.class(class)?;
                self.register(&class.name, object, false);
            }
        }
        Ok(())
    }

    fn result(&mut self, value: &'a Expr) -> Result<()> {
        let value = self.value(value)?;
        self.emit(&[SRV, value]);
        self.emit(&[RET]);
        Ok(())
    }

    /// 定義した関数やクラスを、置かれた場所に応じて使えるようにする。
    fn register(&mut self, name: &Str, object: Object, binds: bool) {
        match self.kind {
            CodeKind::TopLevel => self.hoisted.push((name.clone(), object, binds)),
            CodeKind::Class => self.object_members.push((name.clone(), object)),
            _ => {
                if object.code().is_some_and(|code| code.kind == CodeKind::Function) {
                    let frame = self.frame;
                    let register = self.temporary();
                    let constant = self.constant(Value::bound(object.clone(), None));
                    self.emit(&[CONST, register, constant]);
                    self.declare(name, register);
                    self.frame = frame;
                }
                self.object_members.push((name.clone(), object));
            }
        }
    }

    fn child(&self, name: Str, kind: CodeKind) -> Generator<'a> {
        let mut generator = Generator::new(
            name,
            kind,
            self.class_name.clone(),
            self.base,
            self.script.clone(),
        );
        generator.position = self.position;
        generator
    }

    fn function(&mut self, function: &'a Function, kind: CodeKind) -> Result<Object> {
        let mut generator = self.child(function.name.clone(), kind);
        generator.position = function.position;
        let result = generator.function_body(function);
        if let Err(error) = result {
            self.position = generator.position;
            return Err(error);
        }
        Ok(generator.finish())
    }

    fn function_body(&mut self, function: &'a Function) -> Result<()> {
        self.scoped(|this| {
            for (index, (name, default)) in function.args.iter().enumerate() {
                let register = this.add_argument(name, index);
                if let Some(default) = default {
                    this.emit(&[CDEQ, register, VOID]);
                    let given = this.branch(JNF);
                    let frame = this.frame;
                    let value = this.value(default)?;
                    this.emit(&[CP, register, value]);
                    this.frame = frame;
                    this.land(given);
                }
            }
            this.args = function.args.len();
            this.unnamed_rest = this.args;
            if let Some(rest) = &function.rest {
                this.add_argument(rest, this.args);
                this.rest_arg = Some(this.args);
            }
            this.scoped(|this| this.statements(&function.body))
        })
    }

    /// 引数は番号の順にレジスターへ入るので、同じ名前が重なっても別の変数にする。
    fn add_argument(&mut self, name: &Str, index: usize) -> i32 {
        let register = FIRST_VARIABLE - index as i32;
        self.scopes
            .last_mut()
            .expect("引数はブロックの中")
            .insert(0, (name.clone(), register));
        self.variable_count = index as i32 + 1;
        self.max_variables = self.max_variables.max(self.variable_count);
        register
    }

    fn class(&mut self, class: &'a Class) -> Result<Object> {
        let mut generator = self.child(class.name.clone(), CodeKind::Class);
        generator.position = class.position;
        generator.class_name = Some(class.name.clone());
        let result = generator.class_body(class);
        if let Err(error) = result {
            self.position = generator.position;
            return Err(error);
        }
        Ok(generator.finish())
    }

    fn class_body(&mut self, class: &'a Class) -> Result<()> {
        let name = self.constant(class.name.clone().into());
        let register = self.temporary();
        self.emit(&[CONST, register, name, ADDCI, THIS, register]);
        self.base = None;
        if !class.bases.is_empty() {
            let mut getter = self.child(class.name.clone(), CodeKind::SuperClassGetter);
            for base in &class.bases {
                let frame = self.frame;
                let register = self.temporary();
                let value = self.value(base)?;
                self.emit(&[
                    CP, register, value, CHGTHIS, register, THIS, CALL, VOID, register, 0,
                ]);
                self.frame = frame;

                getter.super_positions.push(getter.code.len());
                getter.result(base)?;
                getter.frame = 1;
            }
            self.super_getter = Some(getter.finish());
        }
        self.emit(&[REGMEMBER]);
        if let [base] = class.bases.as_slice() {
            self.base = Some(base);
        }
        self.scoped(|this| this.statements(&class.body))
    }

    fn switch(&mut self, value: &'a Expr, body: &'a [Stmt]) -> Result<()> {
        let subject = self.temporary();
        let register = self.value(value)?;
        self.emit(&[CP, subject, register]);
        self.frame = subject + 1;
        let is_case = |statement: &Stmt| matches!(statement.kind, StmtKind::Case(_));
        // 比較をすべて先に並べ、一致した `case` の中身へ飛ぶ。
        let mut targets = Vec::new();
        let mut default = None;
        for (index, statement) in body.iter().enumerate() {
            let StmtKind::Case(value) = &statement.kind else {
                continue;
            };
            self.position = statement.position;
            let Some(value) = value else {
                default = Some(index);
                continue;
            };
            let frame = self.frame;
            let register = self.value(value)?;
            self.emit(&[CEQ, subject, register]);
            self.frame = frame;
            targets.push((index, self.branch(JF)));
        }
        let otherwise = self.branch(JMP);
        targets.extend(default.map(|index| (index, otherwise)));
        self.nests.push(Nest::Loop {
            breaks: Vec::new(),
            continues: None,
        });
        let mut at = 0;
        while at < body.len() {
            if is_case(&body[at]) {
                for &(_, branch) in targets.iter().filter(|(index, _)| *index == at) {
                    self.land(branch);
                }
                at += 1;
                continue;
            }
            let length = body[at..]
                .iter()
                .take_while(|statement| !is_case(statement))
                .count();
            self.scoped(|this| this.statements(&body[at..at + length]))?;
            at += length;
        }
        if default.is_none() {
            self.land(otherwise);
        }
        self.end_loop();
        Ok(())
    }

    fn end_continues(&mut self) {
        if let Some(Nest::Loop { continues, .. }) = self.nests.last_mut() {
            for at in continues.replace(Vec::new()).unwrap_or_default() {
                self.land(at);
            }
        }
    }

    fn end_loop(&mut self) {
        if let Some(Nest::Loop { breaks, .. }) = self.nests.pop() {
            for at in breaks {
                self.land(at);
            }
        }
    }

    fn leave(&mut self, continues: bool) -> Result<()> {
        for index in (0..self.nests.len()).rev() {
            match &self.nests[index] {
                Nest::Try => self.emit(&[EXTRY]),
                Nest::Loop { continues: None, .. } if continues => {}
                Nest::Loop { .. } => {
                    let at = self.branch(JMP);
                    if let Nest::Loop {
                        breaks,
                        continues: targets,
                    } = &mut self.nests[index]
                    {
                        if continues {
                            targets.as_mut().unwrap_or(breaks)
                        } else {
                            breaks
                        }
                        .push(at);
                    }
                    return Ok(());
                }
                Nest::With(_) => {}
            }
        }
        Err(Error::message(
            "break または continue をここに置くことはできません",
        ))
    }

    fn branch_unless(&mut self, condition: &'a Expr) -> Result<usize> {
        let frame = self.frame;
        let inverted = self.test(condition)?;
        self.frame = frame;
        Ok(self.branch(if inverted { JF } else { JNF }))
    }

    /// 条件をフラグに入れる。フラグが逆の意味になるときは `true` を返す。
    fn test(&mut self, expression: &'a Expr) -> Result<bool> {
        self.position = expression.position;
        match &expression.kind {
            ExprKind::Not(operand) => Ok(!self.test(operand)?),
            ExprKind::Compare(operation, inverted, left, right) => {
                let left = self.value(left)?;
                let right = self.value(right)?;
                self.emit(&[*operation, left, right]);
                Ok(*inverted)
            }
            ExprKind::And(left, right) | ExprKind::Or(left, right) => {
                let is_or = matches!(expression.kind, ExprKind::Or(..));
                let inverted = self.test(left)?;
                let end = self.branch(if is_or != inverted { JF } else { JNF });
                if self.test(right)? != inverted {
                    self.emit(&[NF]);
                }
                self.land(end);
                Ok(inverted)
            }
            _ => {
                let value = self.value(expression)?;
                self.emit(&[TT, value]);
                Ok(false)
            }
        }
    }

    /// 書き換えてもよい一時レジスターに値を入れる。
    fn fresh(&mut self, expression: &'a Expr) -> Result<i32> {
        let value = self.value(expression)?;
        if value > 0 && !self.is_with_register(value) {
            return Ok(value);
        }
        let register = self.temporary();
        self.emit(&[CP, register, value]);
        Ok(register)
    }

    fn is_with_register(&self, register: i32) -> bool {
        self.nests
            .iter()
            .any(|nest| matches!(nest, Nest::With(with) if *with == register))
    }

    /// 式の値が入ったレジスターを返す。
    fn value(&mut self, expression: &'a Expr) -> Result<i32> {
        self.position = expression.position;
        match &expression.kind {
            ExprKind::Constant(Value::Void) | ExprKind::Void => Ok(VOID),
            ExprKind::Constant(value) => Ok(self.load(value.clone())),
            ExprKind::This => Ok(THIS),
            ExprKind::Super => self.with_base(|this, base| this.value(base)),
            ExprKind::Global => {
                let register = self.temporary();
                self.emit(&[GLOBAL, register]);
                Ok(register)
            }
            ExprKind::Function(function) => {
                let object = self.function(function, CodeKind::ExprFunction)?;
                Ok(self.load(Value::bound(object, None)))
            }
            ExprKind::Symbol(name) => {
                if let Some(register) = self.find_variable(name) {
                    return Ok(register);
                }
                let place = self.place(expression)?;
                Ok(self.read(&place))
            }
            ExprKind::Member(..)
            | ExprKind::WithMember(_)
            | ExprKind::Index(..)
            | ExprKind::IgnoreProperty(_)
            | ExprKind::Property(_) => {
                let register = self.temporary();
                let place = self.place(expression)?;
                self.read_into(&place, register);
                self.frame = register + 1;
                Ok(register)
            }
            ExprKind::Not(_) | ExprKind::Compare(..) | ExprKind::And(..) | ExprKind::Or(..) => {
                let register = self.temporary();
                let inverted = self.test(expression)?;
                self.emit(&[if inverted { SETNF } else { SETF }, register]);
                self.frame = register + 1;
                Ok(register)
            }
            ExprKind::Binary(operation, left, right) => {
                let left = self.fresh(left)?;
                let right = self.value(right)?;
                self.emit(&[*operation, left, right]);
                self.frame = left + 1;
                Ok(left)
            }
            ExprKind::Unary(operation, operand) => {
                let register = self.fresh(operand)?;
                self.emit(&[*operation, register]);
                Ok(register)
            }
            ExprKind::Eval(operand) => {
                let register = self.fresh(operand)?;
                self.emit(&[EVAL, register]);
                Ok(register)
            }
            ExprKind::InstanceOf(left, right) => {
                let left = self.fresh(left)?;
                let right = self.value(right)?;
                self.emit(&[CHKINS, left, right]);
                Ok(left)
            }
            ExprKind::InContextOf(function, context) => {
                let function = self.fresh(function)?;
                let context = self.value(context)?;
                self.emit(&[CHGTHIS, function, context]);
                Ok(function)
            }
            ExprKind::Conditional(condition, then, otherwise) => {
                let register = self.temporary();
                let skip = self.branch_unless(condition)?;
                let value = self.value(then)?;
                self.emit(&[CP, register, value]);
                let end = self.branch(JMP);
                self.land(skip);
                self.frame = register + 1;
                let value = self.value(otherwise)?;
                self.emit(&[CP, register, value]);
                self.land(end);
                self.frame = register + 1;
                Ok(register)
            }
            ExprKind::Comma(first, second) => {
                self.effect(first)?;
                self.value(second)
            }
            // 原作ではエラーだが、`eval` の結果を使わないときには許されるので、常に void とする。
            ExprKind::When(..) | ExprKind::Swap(..) => {
                self.effect(expression)?;
                let register = self.temporary();
                self.emit(&[CL, register]);
                Ok(register)
            }
            ExprKind::Assign(target, value) => {
                let value = self.value(value)?;
                let place = self.place(target)?;
                self.write(&place, value);
                Ok(value)
            }
            ExprKind::Modify(operation, target, value) => {
                let register = self.temporary();
                self.modify(*operation, target, value, register)
            }
            ExprKind::Step(operation, target, is_postfix) => {
                let register = self.temporary();
                self.step(*operation, target, *is_postfix, register)
            }
            ExprKind::Delete(target) => {
                let register = self.temporary();
                self.delete(target, register)?;
                Ok(register)
            }
            ExprKind::TypeOf(target) => {
                if let ExprKind::Member(..) | ExprKind::Index(..) | ExprKind::WithMember(_) = target.kind {
                    let register = self.temporary();
                    let Place::Member { object, name, direct } = self.place(target)? else {
                        unreachable!()
                    };
                    self.emit(&[if direct { TYPEOFD } else { TYPEOFI }, register, object, name]);
                    return Ok(register);
                }
                let register = self.fresh(target)?;
                self.emit(&[TYPEOF, register]);
                Ok(register)
            }
            ExprKind::New(class, arguments) => {
                let register = self.temporary();
                let arguments = self.arguments(arguments)?;
                let class = self.value(class)?;
                self.emit(&[&[NEW, register, class], arguments.as_slice()].concat());
                self.frame = register + 1;
                Ok(register)
            }
            ExprKind::Call(function, arguments) => {
                let register = self.temporary();
                self.call(function, arguments, register)?;
                self.frame = register + 1;
                Ok(register)
            }
            ExprKind::Array(items) => self.array(items),
            ExprKind::Dictionary(items) => self.dictionary(items),
            ExprKind::RegExp(pattern) => {
                let register = self.new_global("RegExp");
                let value = self.load(pattern.clone().into());
                let compile = self.constant("_compile".into());
                self.emit(&[CALLD, VOID, register, compile, 1, value]);
                self.frame = register + 1;
                Ok(register)
            }
        }
    }

    /// 値を捨てて、式を実行する。
    fn effect(&mut self, expression: &'a Expr) -> Result<()> {
        self.position = expression.position;
        let frame = self.frame;
        match &expression.kind {
            ExprKind::When(operation, condition) => {
                let skip = self.branch_unless(condition)?;
                self.effect(operation)?;
                self.land(skip);
            }
            ExprKind::Swap(left, right) => {
                let first = self.fresh(left)?;
                let second = self.fresh(right)?;
                let place = self.place(left)?;
                self.write(&place, second);
                let place = self.place(right)?;
                self.write(&place, first);
            }
            ExprKind::Comma(first, second) => {
                self.effect(first)?;
                self.effect(second)?;
            }
            ExprKind::Conditional(condition, then, otherwise) => {
                let skip = self.branch_unless(condition)?;
                self.effect(then)?;
                let end = self.branch(JMP);
                self.land(skip);
                self.effect(otherwise)?;
                self.land(end);
            }
            ExprKind::And(..) | ExprKind::Or(..) | ExprKind::Compare(..) | ExprKind::Not(_) => {
                self.test(expression)?;
            }
            ExprKind::Modify(operation, target, value) => {
                self.modify(*operation, target, value, VOID)?;
            }
            ExprKind::Step(operation, target, _) => {
                self.step(*operation, target, false, VOID)?;
            }
            ExprKind::Delete(target) => self.delete(target, VOID)?,
            ExprKind::Call(function, arguments) => self.call(function, arguments, VOID)?,
            ExprKind::Eval(operand) => {
                let register = self.fresh(operand)?;
                self.emit(&[EEXP, register]);
            }
            _ => {
                self.value(expression)?;
            }
        }
        self.frame = frame;
        Ok(())
    }

    fn load(&mut self, value: Value) -> i32 {
        let constant = self.constant(value);
        let register = self.temporary();
        self.emit(&[CONST, register, constant]);
        register
    }

    fn with_base<T>(&mut self, operation: impl FnOnce(&mut Self, &'a Expr) -> Result<T>) -> Result<T> {
        let base = self
            .base
            .ok_or_else(|| Error::message("super が指す基底クラスがありません"))?;
        let previous = std::mem::replace(&mut self.global_only, true);
        let result = operation(self, base);
        self.global_only = previous;
        result
    }

    /// 書き込む場所を求める。途中の値は一時レジスターに残る。
    fn place(&mut self, expression: &'a Expr) -> Result<Place> {
        self.position = expression.position;
        Ok(match &expression.kind {
            ExprKind::Symbol(name) => {
                if let Some(register) = self.find_variable(name) {
                    return Ok(Place::Local(register));
                }
                let object = if self.global_only {
                    let register = self.temporary();
                    self.emit(&[GLOBAL, register]);
                    register
                } else {
                    SCOPE
                };
                Place::Member {
                    object,
                    name: self.constant(name.clone().into()),
                    direct: true,
                }
            }
            ExprKind::Super => return self.with_base(|this, base| this.place(base)),
            ExprKind::Member(object, name) => {
                let object = self.value(object)?;
                Place::Member {
                    object,
                    name: self.constant(name.clone().into()),
                    direct: true,
                }
            }
            ExprKind::WithMember(name) => {
                let with = self.nests.iter().rev().find_map(|nest| match nest {
                    Nest::With(register) => Some(*register),
                    _ => None,
                });
                let object = match with {
                    Some(register) => register,
                    // with の外では、グローバルオブジェクトを指す。
                    None => {
                        let register = self.temporary();
                        self.emit(&[GLOBAL, register]);
                        register
                    }
                };
                Place::Member {
                    object,
                    name: self.constant(name.clone().into()),
                    direct: true,
                }
            }
            ExprKind::Index(object, index) => {
                let object = self.value(object)?;
                Place::Member {
                    object,
                    name: self.value(index)?,
                    direct: false,
                }
            }
            ExprKind::IgnoreProperty(target) => match self.place(target)? {
                Place::Member { object, name, direct } => Place::Raw { object, name, direct },
                place => place,
            },
            ExprKind::Property(target) => Place::Property(self.value(target)?),
            ExprKind::Comma(first, second) => {
                self.effect(first)?;
                self.place(second)?
            }
            _ => return Err(Error::message("不正な代入か不正な式の操作です")),
        })
    }

    fn read(&mut self, place: &Place) -> i32 {
        let register = self.temporary();
        self.read_into(place, register);
        register
    }

    fn read_into(&mut self, place: &Place, register: i32) {
        match *place {
            Place::Local(variable) => self.emit(&[CP, register, variable]),
            Place::Member { object, name, direct } => {
                self.emit(&[if direct { GPD } else { GPI }, register, object, name]);
            }
            Place::Raw { object, name, direct } => {
                self.emit(&[if direct { GPDS } else { GPIS }, register, object, name]);
            }
            Place::Property(property) => self.emit(&[GETP, register, property]),
        }
    }

    fn write(&mut self, place: &Place, value: i32) {
        match *place {
            Place::Local(variable) => self.emit(&[CP, variable, value]),
            Place::Member {
                object: SCOPE,
                name,
                direct,
            } => {
                self.emit(&[if direct { SPD } else { SPI }, SCOPE, name, value]);
            }
            Place::Member { object, name, direct } => {
                self.emit(&[if direct { SPDE } else { SPIE }, object, name, value]);
            }
            Place::Raw { object, name, direct } => {
                self.emit(&[if direct { SPDS } else { SPIS }, object, name, value]);
            }
            Place::Property(property) => self.emit(&[SETP, property, value]),
        }
    }

    /// `register` が 0 なら結果を捨てる。
    fn modify(&mut self, operation: i32, target: &'a Expr, value: &'a Expr, register: i32) -> Result<i32> {
        let value = self.value(value)?;
        match self.place(target)? {
            Place::Local(variable) => {
                self.emit(&[operation, variable, value]);
                return Ok(variable);
            }
            Place::Member { object, name, direct } => {
                self.emit(&[
                    operation + if direct { 1 } else { 2 },
                    register,
                    object,
                    name,
                    value,
                ]);
            }
            Place::Property(property) => self.emit(&[operation + 3, register, property, value]),
            Place::Raw { .. } => return Err(Error::message("不正な代入か不正な式の操作です")),
        }
        Ok(register)
    }

    fn step(&mut self, operation: i32, target: &'a Expr, is_postfix: bool, register: i32) -> Result<i32> {
        let place = self.place(target)?;
        if is_postfix {
            self.read_into(&place, register);
        }
        let result = if is_postfix { VOID } else { register };
        match place {
            Place::Local(variable) => {
                self.emit(&[operation, variable]);
                return Ok(if is_postfix { register } else { variable });
            }
            Place::Member { object, name, direct } => {
                self.emit(&[operation + if direct { 1 } else { 2 }, result, object, name]);
            }
            Place::Property(property) => self.emit(&[operation + 3, result, property]),
            Place::Raw { .. } => return Err(Error::message("不正な代入か不正な式の操作です")),
        }
        Ok(register)
    }

    fn delete(&mut self, target: &'a Expr, register: i32) -> Result<()> {
        match self.place(target)? {
            Place::Member { object, name, direct } => {
                self.emit(&[if direct { DELD } else { DELI }, register, object, name]);
            }
            Place::Local(variable) => {
                for scope in &mut self.scopes {
                    scope.retain(|&(_, register)| register != variable);
                }
                if register != VOID {
                    let constant = self.constant(true.into());
                    self.emit(&[CONST, register, constant]);
                }
            }
            _ => return Err(Error::message("不正な代入か不正な式の操作です")),
        }
        Ok(())
    }

    /// 引数の値を計算し、呼び出し命令の後ろに並べる語を返す。
    fn arguments(&mut self, arguments: &'a Arguments) -> Result<Vec<i32>> {
        let Arguments::List(arguments) = arguments else {
            return Ok(vec![-1]);
        };
        let expands = arguments
            .iter()
            .any(|argument| matches!(argument, Argument::Expand(_) | Argument::ExpandUnnamed));
        let mut words = if expands {
            vec![-2, arguments.len() as i32]
        } else {
            vec![arguments.len() as i32]
        };
        for argument in arguments {
            let (kind, register) = match argument {
                Argument::Omitted => (0, VOID),
                Argument::Value(value) => (0, self.value(value)?),
                Argument::Expand(value) => (1, self.value(value)?),
                Argument::ExpandUnnamed => (2, VOID),
            };
            if expands {
                words.push(kind);
            }
            words.push(register);
        }
        Ok(words)
    }

    fn call(&mut self, function: &'a Expr, arguments: &'a Arguments, register: i32) -> Result<()> {
        let position = self.position;
        let arguments = self.arguments(arguments)?;
        let is_member = match &function.kind {
            ExprKind::Member(..) | ExprKind::Index(..) => true,
            ExprKind::Symbol(name) => self.find_variable(name).is_none(),
            _ => false,
        };
        let head = if is_member {
            let Place::Member { object, name, direct } = self.place(function)? else {
                unreachable!()
            };
            vec![if direct { CALLD } else { CALLI }, register, object, name]
        } else {
            vec![CALL, register, self.value(function)?]
        };
        self.position = position;
        self.emit(&[head, arguments].concat());
        Ok(())
    }

    /// `new global.クラス名()`
    fn new_global(&mut self, class: &str) -> i32 {
        let register = self.temporary();
        let class_register = self.temporary();
        let name = self.constant(class.into());
        self.emit(&[
            GLOBAL,
            register,
            GPD,
            class_register,
            register,
            name,
            NEW,
            register,
            class_register,
            0,
        ]);
        self.frame = register + 1;
        register
    }

    fn array(&mut self, items: &'a [Option<Expr>]) -> Result<i32> {
        let array = self.new_global("Array");
        for (index, item) in items.iter().enumerate() {
            let position = self.load(index.into());
            let value = item.as_ref().map_or(Ok(VOID), |item| self.value(item))?;
            self.emit(&[SPIS, array, position, value]);
            self.frame = array + 1;
        }
        Ok(array)
    }

    fn dictionary(&mut self, items: &'a [(Expr, Expr)]) -> Result<i32> {
        let dictionary = self.new_global("Dictionary");
        for (key, value) in items {
            let key = self.value(key)?;
            let value = self.value(value)?;
            self.emit(&[SPIS, dictionary, key, value]);
            self.frame = dictionary + 1;
        }
        Ok(dictionary)
    }
}
