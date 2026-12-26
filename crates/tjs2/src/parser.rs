//! 構文解析。

use std::rc::Rc;

use crate::{
    Error, Object, Result, Str, Value,
    ast::*,
    lexer::{Constant, Lexer, Token},
    opcode::*,
};

pub struct Parser<'a> {
    lexer: Lexer<'a>,
    token: Token,
    position: u32,
}

impl<'a> Parser<'a> {
    pub fn new(source: &'a [u16]) -> Self {
        Self {
            lexer: Lexer::new(source),
            token: Token::End,
            position: 0,
        }
    }

    pub fn position(&self) -> u32 {
        self.position.max(self.lexer.position)
    }

    pub fn program(&mut self) -> Result<Vec<Stmt>> {
        self.advance()?;
        let mut statements = Vec::new();
        while self.token != Token::End {
            statements.push(self.statement()?);
        }
        Ok(statements)
    }

    /// 1 つの式だけを読む。末尾の `;` は省略できる。
    pub fn expression(&mut self) -> Result<Expr> {
        self.advance()?;
        let expression = self.expr()?;
        self.accept(";")?;
        if self.token != Token::End {
            return Err(self.unexpected());
        }
        Ok(expression)
    }

    fn advance(&mut self) -> Result<Token> {
        let next = self.lexer.next()?;
        self.position = self.lexer.position;
        Ok(std::mem::replace(&mut self.token, next))
    }

    fn unexpected(&self) -> Error {
        Error::message(match &self.token {
            Token::End => "文法エラーです: 途中で終わっています".to_string(),
            Token::Word(word) => format!("文法エラーです: \"{word}\""),
            Token::Symbol(name) => format!("文法エラーです: \"{name}\""),
            _ => "文法エラーです: 値の位置が不正です".to_string(),
        })
    }

    fn is(&self, word: &str) -> bool {
        matches!(self.token, Token::Word(token) if token == word)
    }

    fn accept(&mut self, word: &str) -> Result<bool> {
        let found = self.is(word);
        if found {
            self.advance()?;
        }
        Ok(found)
    }

    fn expect(&mut self, word: &str) -> Result<()> {
        if self.accept(word)? {
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    fn name(&mut self) -> Result<Str> {
        match &self.token {
            Token::Symbol(name) => {
                let name = name.clone();
                self.advance()?;
                Ok(name)
            }
            _ => Err(self.unexpected()),
        }
    }

    /// 型の指定は、書けるだけで意味を持たない。
    fn skip_type(&mut self) -> Result<()> {
        if self.accept(":")? {
            match self.token {
                Token::Symbol(_) | Token::Word("void" | "int" | "real" | "string" | "octet") => {
                    self.advance()?;
                }
                _ => return Err(self.unexpected()),
            }
        }
        Ok(())
    }

    fn block(&mut self) -> Result<Vec<Stmt>> {
        self.expect("{")?;
        let mut statements = Vec::new();
        while !self.is("}") {
            if self.token == Token::End {
                return Err(self.unexpected());
            }
            statements.push(self.statement()?);
        }
        self.advance()?;
        Ok(statements)
    }

    fn boxed_statement(&mut self) -> Result<Box<Stmt>> {
        self.statement().map(Box::new)
    }

    fn parenthesized(&mut self) -> Result<Expr> {
        self.expect("(")?;
        let expression = self.expr()?;
        self.expect(")")?;
        Ok(expression)
    }

    fn statement(&mut self) -> Result<Stmt> {
        let position = self.position;
        let Token::Word(word) = self.token else {
            let expression = self.expr()?;
            self.expect(";")?;
            return Ok(Stmt {
                position,
                kind: StmtKind::Expr(expression),
            });
        };
        let kind = match word {
            ";" => {
                self.advance()?;
                StmtKind::Empty
            }
            "{" => StmtKind::Block(self.block()?),
            "var" | "const" => {
                let variables = self.variables()?;
                self.expect(";")?;
                variables
            }
            "if" => {
                self.advance()?;
                let condition = self.parenthesized()?;
                let then = self.boxed_statement()?;
                let otherwise = if self.accept("else")? {
                    Some(self.boxed_statement()?)
                } else {
                    None
                };
                StmtKind::If(condition, then, otherwise)
            }
            "while" => {
                self.advance()?;
                StmtKind::While(self.parenthesized()?, self.boxed_statement()?)
            }
            "do" => {
                self.advance()?;
                let body = self.boxed_statement()?;
                self.expect("while")?;
                let condition = self.parenthesized()?;
                self.expect(";")?;
                StmtKind::DoWhile(body, condition)
            }
            "for" => self.for_statement()?,
            "switch" => {
                self.advance()?;
                StmtKind::Switch(self.parenthesized()?, self.block()?)
            }
            "case" => {
                self.advance()?;
                let value = self.expr()?;
                self.expect(":")?;
                StmtKind::Case(Some(value))
            }
            "default" => {
                self.advance()?;
                self.expect(":")?;
                StmtKind::Case(None)
            }
            "with" => {
                self.advance()?;
                StmtKind::With(self.parenthesized()?, self.boxed_statement()?)
            }
            "try" => {
                self.advance()?;
                let body = self.boxed_statement()?;
                self.expect("catch")?;
                let mut name = None;
                if self.accept("(")? {
                    if !self.is(")") {
                        name = Some(self.name()?);
                    }
                    self.expect(")")?;
                }
                StmtKind::Try(body, name, self.boxed_statement()?)
            }
            "throw" => {
                self.advance()?;
                let value = self.expr()?;
                self.expect(";")?;
                StmtKind::Throw(value)
            }
            "return" => {
                self.advance()?;
                let value = if self.is(";") { None } else { Some(self.expr()?) };
                self.expect(";")?;
                StmtKind::Return(value)
            }
            "break" | "continue" | "debugger" => {
                self.advance()?;
                self.expect(";")?;
                match word {
                    "break" => StmtKind::Break,
                    "continue" => StmtKind::Continue,
                    _ => StmtKind::Empty,
                }
            }
            "function" => return self.function_statement(position),
            "property" => {
                self.advance()?;
                StmtKind::Property(Rc::new(self.property()?))
            }
            "class" => {
                self.advance()?;
                let name = self.name()?;
                let mut bases = Vec::new();
                if self.accept("extends")? {
                    bases.push(self.assignment()?);
                    while self.accept(",")? {
                        bases.push(self.assignment()?);
                    }
                }
                StmtKind::Class(Rc::new(Class {
                    position,
                    name,
                    bases,
                    body: self.block()?,
                }))
            }
            _ => {
                let expression = self.expr()?;
                self.expect(";")?;
                StmtKind::Expr(expression)
            }
        };
        Ok(Stmt { position, kind })
    }

    /// 名前のない関数で始まる文は、式として読む。
    fn function_statement(&mut self, position: u32) -> Result<Stmt> {
        self.advance()?;
        if let Token::Symbol(name) = self.token.clone() {
            self.advance()?;
            let function = Rc::new(self.function(position, name)?);
            return Ok(Stmt {
                position,
                kind: StmtKind::Function(function),
            });
        }
        let function = self.anonymous_function(position)?;
        let expression = self.expr_from(function)?;
        self.expect(";")?;
        Ok(Stmt {
            position,
            kind: StmtKind::Expr(expression),
        })
    }

    fn anonymous_function(&mut self, position: u32) -> Result<Expr> {
        let function = Rc::new(self.function(position, "(anonymous)".into())?);
        Ok(Expr {
            position,
            kind: ExprKind::Function(function),
        })
    }

    fn variables(&mut self) -> Result<StmtKind> {
        self.advance()?;
        let mut variables = Vec::new();
        loop {
            let name = self.name()?;
            self.skip_type()?;
            let value = if self.accept("=")? {
                Some(self.assignment()?)
            } else {
                None
            };
            variables.push((name, value));
            if !self.accept(",")? {
                return Ok(StmtKind::Var(variables));
            }
        }
    }

    fn for_statement(&mut self) -> Result<StmtKind> {
        self.advance()?;
        self.expect("(")?;
        let position = self.position;
        let first = if self.is(";") {
            None
        } else if self.is("var") || self.is("const") {
            Some(self.variables()?)
        } else {
            Some(StmtKind::Expr(self.expr()?))
        };
        self.expect(";")?;
        let condition = if self.is(";") { None } else { Some(self.expr()?) };
        self.expect(";")?;
        let next = if self.is(")") { None } else { Some(self.expr()?) };
        self.expect(")")?;
        let first = first.map(|kind| Box::new(Stmt { position, kind }));
        Ok(StmtKind::For(first, condition, next, self.boxed_statement()?))
    }

    fn function(&mut self, position: u32, name: Str) -> Result<Function> {
        let mut args = Vec::new();
        let mut rest = None;
        if self.accept("(")? {
            while !self.is(")") {
                if self.accept("*")? {
                    break;
                }
                let name = self.name()?;
                self.skip_type()?;
                if self.accept("*")? {
                    rest = Some(name);
                    break;
                }
                let default = if self.accept("=")? {
                    Some(self.assignment()?)
                } else {
                    None
                };
                args.push((name, default));
                if !self.accept(",")? {
                    break;
                }
            }
            self.expect(")")?;
        }
        self.skip_type()?;
        Ok(Function {
            position,
            name,
            args,
            rest,
            body: self.block()?,
        })
    }

    fn property(&mut self) -> Result<Property> {
        let name = self.name()?;
        let (mut setter, mut getter) = (None, None);
        self.expect("{")?;
        while !self.is("}") {
            let position = self.position;
            if self.accept("setter")? {
                self.expect("(")?;
                let arg = self.name()?;
                self.skip_type()?;
                self.expect(")")?;
                let args = vec![(arg, None)];
                setter = Some(Function {
                    position,
                    name: "(setter)".into(),
                    args,
                    rest: None,
                    body: self.block()?,
                });
            } else {
                self.expect("getter")?;
                if self.accept("(")? {
                    self.expect(")")?;
                }
                self.skip_type()?;
                let name = "(getter)".into();
                getter = Some(Function {
                    position,
                    name,
                    args: Vec::new(),
                    rest: None,
                    body: self.block()?,
                });
            }
        }
        self.advance()?;
        Ok(Property { name, setter, getter })
    }

    fn expr(&mut self) -> Result<Expr> {
        let first = self.unary()?;
        self.expr_from_unary(first)
    }

    /// 先頭の項を読み終えたところから、式の残りを読む。
    fn expr_from(&mut self, first: Expr) -> Result<Expr> {
        let first = self.postfix(first)?;
        let first = self.after_postfix(first)?;
        self.expr_from_unary(first)
    }

    fn expr_from_unary(&mut self, first: Expr) -> Result<Expr> {
        let position = first.position;
        let mut left = self.assignment_from(first)?;
        while self.accept(",")? {
            let right = self.assignment()?;
            left = Expr {
                position,
                kind: ExprKind::Comma(left.into(), right.into()),
            };
        }
        if self.accept("if")? {
            let condition = self.expr()?;
            left = Expr {
                position,
                kind: ExprKind::When(left.into(), condition.into()),
            };
        }
        Ok(left)
    }

    fn assignment(&mut self) -> Result<Expr> {
        let first = self.unary()?;
        self.assignment_from(first)
    }

    fn assignment_from(&mut self, first: Expr) -> Result<Expr> {
        let left = self.conditional_from(first)?;
        let Token::Word(word) = self.token else {
            return Ok(left);
        };
        let position = self.position;
        let operation = match word {
            "=" | "<->" => 0,
            "&=" => BAND,
            "|=" => BOR,
            "^=" => BXOR,
            "-=" => SUB,
            "+=" => ADD,
            "%=" => MOD,
            "/=" => DIV,
            "\\=" => IDIV,
            "*=" => MUL,
            "||=" => LOR,
            "&&=" => LAND,
            ">>=" => SAR,
            "<<=" => SAL,
            ">>>=" => SR,
            _ => return Ok(left),
        };
        self.advance()?;
        let (left, right) = (Box::new(left), Box::new(self.assignment()?));
        let kind = match word {
            "=" => ExprKind::Assign(left, right),
            "<->" => ExprKind::Swap(left, right),
            _ => ExprKind::Modify(operation, left, right),
        };
        Ok(Expr { position, kind })
    }

    fn conditional(&mut self) -> Result<Expr> {
        let first = self.unary()?;
        self.conditional_from(first)
    }

    fn conditional_from(&mut self, first: Expr) -> Result<Expr> {
        let condition = self.binary(first, 0)?;
        let position = self.position;
        if !self.accept("?")? {
            return Ok(condition);
        }
        let then = self.conditional()?;
        self.expect(":")?;
        let otherwise = self.conditional()?;
        let kind = ExprKind::Conditional(condition.into(), then.into(), otherwise.into());
        Ok(Expr { position, kind })
    }

    /// 二項演算子の優先順位。大きいほど先に結びつく。
    fn precedence(&self) -> Option<(&'static str, u8)> {
        let Token::Word(word) = self.token else {
            return None;
        };
        let level = match word {
            "||" => 1,
            "&&" => 2,
            "|" => 3,
            "^" => 4,
            "&" => 5,
            "!=" | "==" | "!==" | "===" => 6,
            "<" | ">" | "<=" | ">=" => 7,
            ">>" | "<<" | ">>>" => 8,
            "+" | "-" => 9,
            "%" | "/" | "\\" | "*" => 10,
            _ => return None,
        };
        Some((word, level))
    }

    fn binary(&mut self, mut left: Expr, minimum: u8) -> Result<Expr> {
        while let Some((word, level)) = self.precedence().filter(|&(_, level)| level > minimum) {
            let position = self.position;
            self.advance()?;
            // `foo(array*)` のように、引数の展開を表す `*`。
            if word == "*" && (self.is(")") || self.is(",")) {
                return Ok(Expr {
                    position,
                    kind: ExprKind::Unary(MUL, left.into()),
                });
            }
            let mut right = self.unary()?;
            right = self.binary(right, level)?;
            let (left_node, right_node) = (Box::new(left), Box::new(right));
            let kind = match word {
                "||" => ExprKind::Or(left_node, right_node),
                "&&" => ExprKind::And(left_node, right_node),
                "|" => ExprKind::Binary(BOR, left_node, right_node),
                "^" => ExprKind::Binary(BXOR, left_node, right_node),
                "&" => ExprKind::Binary(BAND, left_node, right_node),
                "!=" => ExprKind::Compare(CEQ, true, left_node, right_node),
                "==" => ExprKind::Compare(CEQ, false, left_node, right_node),
                "!==" => ExprKind::Compare(CDEQ, true, left_node, right_node),
                "===" => ExprKind::Compare(CDEQ, false, left_node, right_node),
                "<" => ExprKind::Compare(CLT, false, left_node, right_node),
                ">" => ExprKind::Compare(CGT, false, left_node, right_node),
                "<=" => ExprKind::Compare(CGT, true, left_node, right_node),
                ">=" => ExprKind::Compare(CLT, true, left_node, right_node),
                ">>" => ExprKind::Binary(SAR, left_node, right_node),
                "<<" => ExprKind::Binary(SAL, left_node, right_node),
                ">>>" => ExprKind::Binary(SR, left_node, right_node),
                "+" => ExprKind::Binary(ADD, left_node, right_node),
                "-" => ExprKind::Binary(SUB, left_node, right_node),
                "%" => ExprKind::Binary(MOD, left_node, right_node),
                "/" => ExprKind::Binary(DIV, left_node, right_node),
                "\\" => ExprKind::Binary(IDIV, left_node, right_node),
                _ => ExprKind::Binary(MUL, left_node, right_node),
            };
            left = Expr { position, kind };
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr> {
        let position = self.position;
        let Token::Word(word) = self.token else {
            let factor = self.factor()?;
            return self.after_factor(factor);
        };
        let operation = match word {
            "!" | "--" | "++" | "delete" | "typeof" | "&" | "*" => 0,
            "~" => BNOT,
            "invalidate" => INV,
            "isvalid" => CHKINV,
            "#" => ASC,
            "$" => CHR,
            "+" => NUM,
            "-" => CHS,
            "int" => INT,
            "real" => REAL,
            "string" => STR,
            "new" => {
                self.advance()?;
                let factor = self.factor()?;
                let call = self.postfix(factor)?;
                let ExprKind::Call(class, arguments) = call.kind else {
                    return Err(self.unexpected());
                };
                return Ok(Expr {
                    position,
                    kind: ExprKind::New(class, arguments),
                });
            }
            _ => {
                let factor = self.factor()?;
                return self.after_factor(factor);
            }
        };
        self.advance()?;
        let operand = self.unary()?;
        let kind = match (word, &operand.kind) {
            ("-", ExprKind::Constant(value @ (Value::Integer(_) | Value::Real(_)))) => {
                ExprKind::Constant(value.negate()?)
            }
            ("!", _) => ExprKind::Not(operand.into()),
            ("--", _) => ExprKind::Step(DEC, operand.into(), false),
            ("++", _) => ExprKind::Step(INC, operand.into(), false),
            ("delete", _) => ExprKind::Delete(operand.into()),
            ("typeof", _) => ExprKind::TypeOf(operand.into()),
            ("&", _) => ExprKind::IgnoreProperty(operand.into()),
            ("*", _) => ExprKind::Property(operand.into()),
            _ => ExprKind::Unary(operation, operand.into()),
        };
        Ok(Expr { position, kind })
    }

    fn after_factor(&mut self, factor: Expr) -> Result<Expr> {
        // `(int)x` のような型変換は、`factor` が読み終えている。
        if matches!(factor.kind, ExprKind::Unary(INT | REAL | STR, _)) {
            return Ok(factor);
        }
        let expression = self.postfix(factor)?;
        self.after_postfix(expression)
    }

    fn after_postfix(&mut self, expression: Expr) -> Result<Expr> {
        let expression = self.in_context_of(expression)?;
        let position = self.position;
        if self.accept("isvalid")? {
            return Ok(Expr {
                position,
                kind: ExprKind::Unary(CHKINV, expression.into()),
            });
        }
        if self.accept("instanceof")? {
            let class = self.unary()?;
            return Ok(Expr {
                position,
                kind: ExprKind::InstanceOf(expression.into(), class.into()),
            });
        }
        Ok(expression)
    }

    fn in_context_of(&mut self, expression: Expr) -> Result<Expr> {
        let position = self.position;
        if !self.accept("incontextof")? {
            return Ok(expression);
        }
        let context = self.factor()?;
        let context = self.postfix(context)?;
        let context = self.in_context_of(context)?;
        Ok(Expr {
            position,
            kind: ExprKind::InContextOf(expression.into(), context.into()),
        })
    }

    fn postfix(&mut self, mut expression: Expr) -> Result<Expr> {
        loop {
            let position = self.position;
            let Token::Word(word) = self.token else {
                return Ok(expression);
            };
            let kind = match word {
                "[" => {
                    self.advance()?;
                    let index = self.expr()?;
                    self.expect("]")?;
                    ExprKind::Index(expression.into(), index.into())
                }
                "(" => {
                    self.advance()?;
                    ExprKind::Call(expression.into(), self.arguments()?)
                }
                "." => ExprKind::Member(expression.into(), self.member_name()?),
                "++" | "--" => {
                    self.advance()?;
                    ExprKind::Step(if word == "++" { INC } else { DEC }, expression.into(), true)
                }
                "!" => {
                    self.advance()?;
                    ExprKind::Eval(expression.into())
                }
                _ => return Ok(expression),
            };
            expression = Expr { position, kind };
        }
    }

    /// 現在の `.` に続く名前を読む。
    fn member_name(&mut self) -> Result<Str> {
        self.token = self.lexer.member_name()?;
        self.position = self.lexer.position;
        self.name()
    }

    /// `(` の後ろから `)` まで。
    fn arguments(&mut self) -> Result<Arguments> {
        if self.accept("...")? {
            self.expect(")")?;
            return Ok(Arguments::PassThrough);
        }
        let mut arguments = Vec::new();
        if self.accept(")")? {
            return Ok(Arguments::List(arguments));
        }
        loop {
            if self.is(",") || self.is(")") {
                arguments.push(Argument::Omitted);
            } else if self.is("*") {
                self.advance()?;
                if self.is(",") || self.is(")") {
                    arguments.push(Argument::ExpandUnnamed);
                } else {
                    let position = self.position;
                    let operand = self.unary()?;
                    let property = Expr {
                        position,
                        kind: ExprKind::Property(operand.into()),
                    };
                    let value = self.assignment_from(property)?;
                    arguments.push(argument(value));
                }
            } else {
                let value = self.assignment()?;
                arguments.push(argument(value));
            }
            if !self.accept(",")? {
                self.expect(")")?;
                return Ok(Arguments::List(arguments));
            }
        }
    }

    fn factor(&mut self) -> Result<Expr> {
        let position = self.position;
        if let Token::Word("function") = self.token {
            self.advance()?;
            return self.anonymous_function(position);
        }
        if let Token::Word(".") = self.token {
            let name = self.member_name()?;
            return Ok(Expr {
                position,
                kind: ExprKind::WithMember(name),
            });
        }
        if let Token::Word(word @ ("/" | "/=")) = self.token {
            let Token::RegExp(pattern) = self.lexer.regexp(word == "/=")? else {
                return Err(self.unexpected());
            };
            self.advance()?;
            return Ok(Expr {
                position,
                kind: ExprKind::RegExp(pattern),
            });
        }
        let kind = match self.advance()? {
            Token::Constant(Constant(value)) => ExprKind::Constant(value),
            Token::Symbol(name) => ExprKind::Symbol(name),
            Token::Word("this") => ExprKind::This,
            Token::Word("super") => ExprKind::Super,
            Token::Word("global") => ExprKind::Global,
            Token::Word("void") => ExprKind::Void,
            Token::Word("[") => ExprKind::Array(self.array()?),
            Token::Word("%") => {
                self.expect("[")?;
                ExprKind::Dictionary(self.dictionary()?)
            }
            Token::Word("(") => return self.after_parenthesis(position),
            token => {
                self.token = token;
                self.position = position;
                return Err(self.unexpected());
            }
        };
        Ok(Expr { position, kind })
    }

    fn after_parenthesis(&mut self, position: u32) -> Result<Expr> {
        let Token::Word(word) = self.token else {
            return self.close_parenthesis();
        };
        let operation = match word {
            "int" => INT,
            "real" => REAL,
            "string" => STR,
            "const" => {
                self.advance()?;
                self.expect(")")?;
                let kind = ExprKind::Constant(self.constant()?);
                return Ok(Expr { position, kind });
            }
            _ => return self.close_parenthesis(),
        };
        self.advance()?;
        if self.accept(")")? {
            let operand = self.unary()?;
            return Ok(Expr {
                position,
                kind: ExprKind::Unary(operation, operand.into()),
            });
        }
        let operand = self.unary()?;
        let first = Expr {
            position,
            kind: ExprKind::Unary(operation, operand.into()),
        };
        let expression = self.expr_from_unary(first)?;
        self.expect(")")?;
        Ok(parenthesized(expression))
    }

    fn close_parenthesis(&mut self) -> Result<Expr> {
        let expression = self.expr()?;
        self.expect(")")?;
        Ok(parenthesized(expression))
    }

    fn array(&mut self) -> Result<Vec<Option<Expr>>> {
        let mut items = Vec::new();
        if self.accept("]")? {
            return Ok(items);
        }
        loop {
            let omitted = self.is(",") || self.is("]");
            items.push(if omitted { None } else { Some(self.assignment()?) });
            if !self.accept(",")? {
                self.expect("]")?;
                return Ok(items);
            }
        }
    }

    fn dictionary(&mut self) -> Result<Vec<(Expr, Expr)>> {
        let mut items = Vec::new();
        while !self.is("]") {
            let position = self.position;
            let key = self.assignment()?;
            let key = if self.accept(":")? {
                let ExprKind::Symbol(name) = key.kind else {
                    return Err(self.unexpected());
                };
                Expr {
                    position,
                    kind: ExprKind::Constant(name.into()),
                }
            } else {
                self.expect(",")?;
                key
            };
            items.push((key, self.assignment()?));
            if !self.accept(",")? {
                break;
            }
        }
        self.expect("]")?;
        Ok(items)
    }

    /// `(const)` に続く配列や辞書。
    fn constant(&mut self) -> Result<Value> {
        if self.accept("[")? {
            let mut items = Vec::new();
            while !self.is("]") {
                items.push(self.constant_item()?);
                if !self.accept(",")? {
                    break;
                }
            }
            self.expect("]")?;
            return Ok(Object::array(items).into());
        }
        self.expect("%")?;
        self.expect("[")?;
        let dictionary = Object::dictionary();
        while !self.is("]") {
            let name = self.constant_item()?.string()?;
            self.expect(",")?;
            dictionary.put(name, self.constant_item()?, 0);
            if !self.accept(",")? {
                break;
            }
        }
        self.expect("]")?;
        Ok(dictionary.into())
    }

    fn constant_item(&mut self) -> Result<Value> {
        let sign = if self.accept("-")? {
            Some(true)
        } else if self.accept("+")? {
            Some(false)
        } else {
            None
        };
        match self.advance()? {
            Token::Constant(Constant(value)) => match sign {
                Some(true) => value.negate(),
                Some(false) => value.number(),
                None => Ok(value),
            },
            Token::Word("void") => Ok(Value::Void),
            Token::Word("(") => {
                self.expect("const")?;
                self.expect(")")?;
                self.constant()
            }
            token => {
                self.token = token;
                Err(self.unexpected())
            }
        }
    }
}

fn argument(value: Expr) -> Argument {
    match value.kind {
        ExprKind::Unary(MUL, array) => Argument::Expand(*array),
        _ => Argument::Value(value),
    }
}

/// 括弧で囲んだ型変換に、後ろの `.` や `[` が結びつくようにする。
fn parenthesized(expression: Expr) -> Expr {
    match expression.kind {
        ExprKind::Unary(INT | REAL | STR, _) => {
            let position = expression.position;
            let void = Expr {
                position,
                kind: ExprKind::Void,
            };
            Expr {
                position,
                kind: ExprKind::Comma(void.into(), expression.into()),
            }
        }
        _ => expression,
    }
}
