//! 字句解析。

use std::collections::HashMap;

use crate::{Error, Result, Str, Value, number};

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    /// 記号と予約語。
    Word(&'static str),
    Symbol(Str),
    Constant(Constant),
    RegExp(Str),
    End,
}

#[derive(Clone)]
pub struct Constant(pub Value);

impl PartialEq for Constant {
    fn eq(&self, other: &Self) -> bool {
        self.0.identical(&other.0)
    }
}

impl std::fmt::Debug for Constant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0.to_display())
    }
}

/// 長いものから順に照合する。
const PUNCTUATION: [&str; 55] = [
    ">>>=", ">>>", ">>=", "<<=", "<->", "===", "!==", "&&=", "||=", "...", ">>", ">=", "<=", "<<", "==",
    "=>", "!=", "&&", "&=", "||", "|=", "++", "+=", "-=", "--", "*=", "/=", "\\=", "%=", "^=", ">", "<", "=",
    "!", "&", "|", ".", "+", "-", "*", "/", "\\", "%", "^", "[", "]", "(", ")", "~", "?", ":", ",", ";", "{",
    "}",
];
const EXTRA_PUNCTUATION: [&str; 2] = ["#", "$"];

const RESERVED: [&str; 55] = [
    "break",
    "continue",
    "const",
    "catch",
    "class",
    "case",
    "debugger",
    "default",
    "delete",
    "do",
    "extends",
    "export",
    "enum",
    "else",
    "function",
    "finally",
    "false",
    "for",
    "global",
    "getter",
    "goto",
    "incontextof",
    "invalidate",
    "instanceof",
    "isvalid",
    "import",
    "int",
    "in",
    "if",
    "null",
    "new",
    "octet",
    "protected",
    "property",
    "private",
    "public",
    "return",
    "real",
    "synchronized",
    "switch",
    "static",
    "setter",
    "string",
    "super",
    "typeof",
    "throw",
    "this",
    "true",
    "try",
    "void",
    "var",
    "while",
    "NaN",
    "Infinity",
    "with",
];

/// 式を埋め込んだ文字列 (`@"..."`) の読み取り状況。
struct Embedded {
    delimiter: u16,
    closing: &'static str,
    nest: usize,
    in_expression: bool,
    needs_plus: bool,
}

enum StringEnd {
    Delimiter,
    Ampersand,
    Dollar,
}

pub struct Lexer<'a> {
    source: &'a [u16],
    at: usize,
    nest: usize,
    if_level: usize,
    embedded: Vec<Embedded>,
    queue: std::collections::VecDeque<Token>,
    /// 直前に返したトークンの位置。
    pub position: u32,
}

const fn unit(character: char) -> u16 {
    character as u16
}

fn is_digit(value: u16) -> bool {
    (unit('0')..=unit('9')).contains(&value)
}

fn is_letter(value: u16) -> bool {
    value >= 0x100 || value == unit('_') || u8::try_from(value).is_ok_and(|value| value.is_ascii_alphabetic())
}

pub fn line_starts(source: &[u16]) -> Vec<u32> {
    let mut starts = vec![0];
    for (index, &value) in source.iter().enumerate() {
        let is_return = value == unit('\r') && source.get(index + 1) != Some(&unit('\n'));
        if value == unit('\n') || is_return {
            starts.push(index as u32 + 1);
        }
    }
    starts
}

impl<'a> Lexer<'a> {
    pub fn new(source: &'a [u16]) -> Self {
        Self {
            source,
            at: 0,
            nest: 0,
            if_level: 0,
            embedded: Vec::new(),
            queue: Default::default(),
            position: 0,
        }
    }

    fn peek(&self, offset: usize) -> u16 {
        self.source.get(self.at + offset).copied().unwrap_or(0)
    }

    fn starts_with(&self, text: &str) -> bool {
        text.bytes()
            .enumerate()
            .all(|(offset, byte)| self.peek(offset) == u16::from(byte))
    }

    fn skip_space(&mut self) {
        while self.at < self.source.len() && number::is_space(self.peek(0)) {
            self.at += 1;
        }
    }

    fn skip_blank(&mut self) -> Result<()> {
        loop {
            self.skip_space();
            if self.starts_with("//") {
                while self.at < self.source.len() && !matches!(self.peek(0), 0x0a | 0x0d) {
                    self.at += 1;
                }
            } else if self.starts_with("/*") {
                self.skip_block_comment()?;
            } else {
                return Ok(());
            }
        }
    }

    fn skip_block_comment(&mut self) -> Result<()> {
        self.at += 2;
        let mut level = 1;
        while level > 0 {
            if self.at >= self.source.len() {
                return Err(Error::message("コメントが閉じられていません"));
            }
            if self.starts_with("/*") {
                level += 1;
                self.at += 2;
            } else if self.starts_with("*/") {
                level -= 1;
                self.at += 2;
            } else {
                self.at += 1;
            }
        }
        Ok(())
    }

    pub fn next(&mut self) -> Result<Token> {
        loop {
            if let Some(token) = self.queue.pop_front() {
                return Ok(token);
            }
            let Some(embedded) = self.embedded.last() else {
                if let Some(token) = self.token()? {
                    return Ok(token);
                }
                continue;
            };
            if embedded.in_expression {
                let (closing, nest) = (embedded.closing, embedded.nest);
                match self.token()? {
                    Some(Token::Word(word)) if word == closing && self.nest == nest => {
                        self.queue.push_back(Token::Word(")"));
                        if let Some(embedded) = self.embedded.last_mut() {
                            embedded.in_expression = false;
                            embedded.needs_plus = true;
                        }
                    }
                    Some(token) => return Ok(token),
                    None => {}
                }
            } else {
                self.embedded_text()?;
            }
        }
    }

    fn embedded_text(&mut self) -> Result<()> {
        let mut embedded = self.embedded.pop().expect("埋め込み文字列の途中");
        self.position = self.at as u32;
        let (text, end) = self.string_body(embedded.delimiter, true)?;
        let finished = matches!(end, StringEnd::Delimiter);
        if !text.is_empty() || (finished && !embedded.needs_plus) {
            if embedded.needs_plus {
                self.queue.push_back(Token::Word("+"));
            }
            self.queue.push_back(Token::Constant(Constant(text.into())));
            embedded.needs_plus = true;
        }
        if finished {
            self.queue.push_back(Token::Word(")"));
            return Ok(());
        }
        if embedded.needs_plus {
            self.queue.push_back(Token::Word("+"));
        }
        self.queue.extend([Token::Word("string"), Token::Word("(")]);
        embedded.in_expression = true;
        embedded.closing = if matches!(end, StringEnd::Ampersand) {
            ";"
        } else {
            "}"
        };
        embedded.nest = self.nest;
        if matches!(end, StringEnd::Dollar) {
            self.nest += 1;
        }
        self.embedded.push(embedded);
        Ok(())
    }

    /// 読み飛ばしただけのときは `None`。
    fn token(&mut self) -> Result<Option<Token>> {
        self.skip_blank()?;
        self.position = self.at as u32;
        if self.at >= self.source.len() || self.peek(0) == 0 {
            if self.if_level > 0 {
                return Err(Error::message("プリプロセッサーの @if が閉じられていません"));
            }
            return Ok(Some(Token::End));
        }
        let first = self.peek(0);
        if first == unit('@') {
            return self.at_sign();
        }
        if first == unit('"') || first == unit('\'') {
            self.at += 1;
            let (text, _) = self.string_body(first, false)?;
            return Ok(Some(Token::Constant(Constant(text.into()))));
        }
        if is_digit(first) || (first == unit('.') && is_digit(self.peek(1))) {
            let (value, length) = number::parse_prefix(&self.source[self.at..])
                .ok_or_else(|| Error::message("数値として読めません"))?;
            self.at += length;
            return Ok(Some(Token::Constant(Constant(value))));
        }
        if first == unit('<') && self.peek(1) == unit('%') {
            return self.octet().map(|octet| Some(Token::Constant(Constant(octet))));
        }
        if is_letter(first) {
            return Ok(Some(self.word()));
        }
        for punctuation in PUNCTUATION.iter().chain(&EXTRA_PUNCTUATION) {
            if self.starts_with(punctuation) {
                self.at += punctuation.len();
                match *punctuation {
                    "[" | "(" | "{" => self.nest += 1,
                    "]" | ")" | "}" => self.nest = self.nest.saturating_sub(1),
                    "=>" => return Ok(Some(Token::Word(","))),
                    _ => {}
                }
                return Ok(Some(Token::Word(punctuation)));
            }
        }
        Err(Error::message(format!("不正な文字です (U+{first:04X})")))
    }

    fn identifier(&mut self) -> Str {
        let start = self.at;
        while is_letter(self.peek(0)) || is_digit(self.peek(0)) {
            self.at += 1;
        }
        Str::from_units(&self.source[start..self.at])
    }

    fn word(&mut self) -> Token {
        let name = self.identifier();
        match RESERVED.iter().find(|word| name.eq_str(word)) {
            Some(&"true") => Token::Constant(Constant(true.into())),
            Some(&"false") => Token::Constant(Constant(false.into())),
            Some(&"null") => Token::Constant(Constant(Value::NULL)),
            Some(&"NaN") => Token::Constant(Constant(Value::Real(f64::NAN))),
            Some(&"Infinity") => Token::Constant(Constant(Value::Real(f64::INFINITY))),
            Some(word) => Token::Word(word),
            None => Token::Symbol(name),
        }
    }

    /// 文字列の中身を読む。隣り合う文字列はつなげる。
    fn string_body(&mut self, delimiter: u16, embeds: bool) -> Result<(Str, StringEnd)> {
        let mut text = Vec::new();
        while self.at < self.source.len() {
            let value = self.peek(0);
            self.at += 1;
            if value == unit('\\') {
                self.escape(&mut text);
            } else if value == delimiter {
                let end = self.at;
                self.skip_space();
                if self.peek(0) != delimiter {
                    self.at = end;
                    return Ok((Str::from_units(text), StringEnd::Delimiter));
                }
                self.at += 1;
            } else if embeds && value == unit('&') {
                return Ok((Str::from_units(text), StringEnd::Ampersand));
            } else if embeds && value == unit('$') && self.peek(0) == unit('{') {
                self.at += 1;
                return Ok((Str::from_units(text), StringEnd::Dollar));
            } else if value == unit('\r') && self.peek(0) == unit('\n') {
            } else {
                text.push(value);
            }
        }
        Err(Error::message("文字列が閉じられていません"))
    }

    fn escape(&mut self, text: &mut Vec<u16>) {
        let value = self.peek(0);
        self.at += 1;
        let digits = |lexer: &mut Self, radix: u32, limit: usize| {
            let mut code = 0u32;
            for _ in 0..limit {
                let Some(digit) =
                    char::from_u32(u32::from(lexer.peek(0))).and_then(|digit| digit.to_digit(radix))
                else {
                    break;
                };
                code = code.wrapping_mul(radix).wrapping_add(digit);
                lexer.at += 1;
            }
            code as u16
        };
        let code = match u8::try_from(value).unwrap_or(0) {
            b'x' | b'X' => digits(self, 16, 4),
            b'0' => digits(self, 8, usize::MAX),
            b'a' => 0x07,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => 0x0a,
            b'r' => 0x0d,
            b't' => 0x09,
            b'v' => 0x0b,
            _ => value,
        };
        text.push(code);
    }

    fn octet(&mut self) -> Result<Value> {
        self.at += 2;
        let mut bytes = Vec::new();
        loop {
            self.skip_blank()?;
            if self.starts_with("%>") {
                self.at += 2;
                return Ok(Value::Octet(bytes.into()));
            }
            if self.at >= self.source.len() {
                return Err(Error::message("オクテット列が閉じられていません"));
            }
            let mut value = None;
            while let Some(digit) =
                char::from_u32(u32::from(self.peek(0))).and_then(|digit| digit.to_digit(16))
            {
                value = Some(value.unwrap_or(0) << 4 | digit);
                self.at += 1;
            }
            match value {
                Some(value) => bytes.push(value as u8),
                None => self.at += 1,
            }
        }
    }

    /// `/` を読んだ直後に、正規表現の残りを読む。
    pub fn regexp(&mut self, starts_with_equal: bool) -> Result<Token> {
        let mut pattern: Vec<u16> = if starts_with_equal {
            vec![unit('=')]
        } else {
            Vec::new()
        };
        let mut escaped = false;
        loop {
            if self.at >= self.source.len() {
                return Err(Error::message("正規表現が閉じられていません"));
            }
            let value = self.peek(0);
            self.at += 1;
            if escaped {
                if value != unit('/') {
                    pattern.push(unit('\\'));
                }
                pattern.push(value);
                escaped = false;
            } else if value == unit('\\') {
                escaped = true;
            } else if value == unit('/') {
                break;
            } else {
                pattern.push(value);
            }
        }
        let mut text: Vec<u16> = "//".encode_utf16().collect();
        while (unit('a')..=unit('z')).contains(&self.peek(0)) {
            text.push(self.peek(0));
            self.at += 1;
        }
        text.push(unit('/'));
        text.extend(pattern);
        Ok(Token::RegExp(Str::from_units(text)))
    }

    /// `.` の後ろでは、予約語も名前として読む。
    pub fn member_name(&mut self) -> Result<Token> {
        if !self.queue.is_empty() {
            return self.next();
        }
        self.skip_blank()?;
        self.position = self.at as u32;
        if is_letter(self.peek(0)) {
            Ok(Token::Symbol(self.identifier()))
        } else {
            self.next()
        }
    }

    fn at_sign(&mut self) -> Result<Option<Token>> {
        let start = self.at;
        self.at += 1;
        self.skip_space();
        let delimiter = self.peek(0);
        if delimiter == unit('"') || delimiter == unit('\'') {
            self.at += 1;
            self.embedded.push(Embedded {
                delimiter,
                closing: ";",
                nest: self.nest,
                in_expression: false,
                needs_plus: false,
            });
            return Ok(Some(Token::Word("(")));
        }
        self.at = start + 1;
        let directive = self.identifier().to_string();
        match directive.as_str() {
            "set" => {
                self.condition()?;
            }
            "if" => {
                if self.condition()? == 0 {
                    self.skip_disabled()?;
                } else {
                    self.if_level += 1;
                }
            }
            "endif" => {
                self.if_level = self
                    .if_level
                    .checked_sub(1)
                    .ok_or_else(|| Error::message("対応する @if のない @endif があります"))?;
            }
            _ => return Err(Error::message("不明なプリプロセッサーの指示です")),
        }
        Ok(None)
    }

    fn skip_disabled(&mut self) -> Result<()> {
        let mut level = 1;
        while level > 0 {
            if self.at >= self.source.len() {
                return Err(Error::message("プリプロセッサーの @if が閉じられていません"));
            }
            if self.starts_with("//") {
                while self.at < self.source.len() && self.peek(0) != unit('\n') {
                    self.at += 1;
                }
            } else if self.starts_with("/*") {
                self.skip_block_comment()?;
            } else if self.peek(0) == unit('@') {
                self.at += 1;
                let directive = self.identifier();
                if directive.eq_str("if") {
                    level += 1;
                } else if directive.eq_str("endif") {
                    level -= 1;
                }
            } else {
                self.at += 1;
            }
        }
        Ok(())
    }

    /// `( ... )` の条件式を計算する。
    fn condition(&mut self) -> Result<i32> {
        self.skip_space();
        let start = self.at;
        let mut level = 0;
        loop {
            match self.peek(0) {
                0x28 => level += 1,
                0x29 => level -= 1,
                0 => return Err(Error::message("プリプロセッサーの条件が閉じられていません")),
                _ => {}
            }
            self.at += 1;
            if level == 0 {
                break;
            }
        }
        let text: String = Str::from_units(&self.source[start..self.at]).to_string();
        Condition {
            text: text
                .chars()
                .filter(|character| !character.is_whitespace())
                .collect(),
            at: 0,
        }
        .assignment()
    }
}

thread_local! {
    static DEFINITIONS: std::cell::RefCell<HashMap<String, i32>> = std::cell::RefCell::default();
}

/// 条件コンパイルに使う変数を設定する。
pub fn define(name: &str, value: i32) {
    DEFINITIONS.with_borrow_mut(|definitions| definitions.insert(name.into(), value));
}

struct Condition {
    text: Vec<char>,
    at: usize,
}

impl Condition {
    fn accept(&mut self, operator: &str) -> bool {
        // `|` と `&` は、`||` と `&&` の一部なら別の演算子。
        let doubled = matches!(operator, "|" | "&")
            && self
                .text
                .get(self.at + 1)
                .is_some_and(|&next| operator.starts_with(next));
        let matches = !doubled
            && operator
                .chars()
                .enumerate()
                .all(|(index, value)| self.text.get(self.at + index) == Some(&value));
        if matches {
            self.at += operator.len();
        }
        matches
    }

    fn name(&mut self) -> String {
        let start = self.at;
        while self
            .text
            .get(self.at)
            .is_some_and(|value| value.is_alphanumeric() || *value == '_')
        {
            self.at += 1;
        }
        self.text[start..self.at].iter().collect()
    }

    fn assignment(&mut self) -> Result<i32> {
        let start = self.at;
        let name = self.name();
        let is_assignment = self.text.get(self.at) == Some(&'=') && self.text.get(self.at + 1) != Some(&'=');
        if !name.is_empty() && is_assignment {
            self.at += 1;
            let value = self.assignment()?;
            define(&name, value);
            return Ok(value);
        }
        self.at = start;
        let mut value = self.binary(0)?;
        while self.accept(",") {
            value = self.assignment()?;
        }
        Ok(value)
    }

    fn binary(&mut self, level: usize) -> Result<i32> {
        const LEVELS: [&[&str]; 9] = [
            &["||"],
            &["&&"],
            &["|"],
            &["^"],
            &["&"],
            &["==", "!="],
            &["<=", ">=", "<", ">"],
            &["+", "-"],
            &["*", "/", "%"],
        ];
        let Some(operators) = LEVELS.get(level) else {
            return self.unary();
        };
        let mut left = self.binary(level + 1)?;
        while let Some(operator) = operators.iter().find(|operator| self.accept(operator)) {
            let right = self.binary(level + 1)?;
            left = match *operator {
                "||" => i32::from(left != 0 || right != 0),
                "&&" => i32::from(left != 0 && right != 0),
                "|" => left | right,
                "^" => left ^ right,
                "&" => left & right,
                "==" => i32::from(left == right),
                "!=" => i32::from(left != right),
                "<=" => i32::from(left <= right),
                ">=" => i32::from(left >= right),
                "<" => i32::from(left < right),
                ">" => i32::from(left > right),
                "+" => left.wrapping_add(right),
                "-" => left.wrapping_sub(right),
                "*" => left.wrapping_mul(right),
                "/" => left.checked_div(right).unwrap_or(0),
                _ => left.checked_rem(right).unwrap_or(0),
            };
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<i32> {
        if self.accept("!") {
            return Ok(i32::from(self.unary()? == 0));
        }
        if self.accept("-") {
            return Ok(self.unary()?.wrapping_neg());
        }
        if self.accept("+") {
            return self.unary();
        }
        if self.accept("(") {
            let value = self.assignment()?;
            return if self.accept(")") {
                Ok(value)
            } else {
                Err(Error::message("プリプロセッサーの条件が不正です"))
            };
        }
        let name = self.name();
        if name.is_empty() {
            return Err(Error::message("プリプロセッサーの条件が不正です"));
        }
        if name.starts_with(|first: char| first.is_ascii_digit()) {
            let units: Vec<u16> = name.encode_utf16().collect();
            return Ok(number::parse(&units).int()? as i32);
        }
        Ok(DEFINITIONS.with_borrow(|definitions| definitions.get(&name).copied().unwrap_or(0)))
    }
}
