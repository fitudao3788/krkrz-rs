//! 次のタグの読み取り。

use krkrz_tjs2::{Result, Str, Value};

use super::{
    Parser, State,
    arguments::{Arguments, TAG_NAME, pairs},
    syntax_error,
};

const OPEN: u16 = b'[' as u16;
const CLOSE: u16 = b']' as u16;
const COMMAND_LINE: u16 = b'@' as u16;
const CONTINUED: u16 = b'\\' as u16;
const ESCAPE: u16 = b'`' as u16;
const ENTITY: u16 = b'&' as u16;
const MACRO_ARGUMENT: u16 = b'%' as u16;
const DEFAULT_VALUE: u16 = b'|' as u16;
const TAB: u16 = b'\t' as u16;
const END: u16 = 0;

pub enum Step {
    Return(Arguments),
    Continue,
    Finished,
}

/// 読んでいるタグ。
struct Tag {
    kind: Kind,
    name: Str,
    arguments: Arguments,
    /// 最後の文字。行全体がタグなら `END`。
    delimiter: u16,
    start: usize,
    /// タグが終わる行。
    last_line: usize,
    condition: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Other,
    If,
    Ignore,
    Else,
    ElseIf,
    EndIf,
    Embed,
    Macro,
    EndMacro,
    MacroPop,
    EraseMacro,
    Jump,
    Call,
    Return,
    ParameterMacro,
    EraseParameterMacro,
}

impl Kind {
    fn new(name: &str) -> Self {
        match name {
            "if" => Self::If,
            "ignore" => Self::Ignore,
            "endif" | "endignore" => Self::EndIf,
            "else" => Self::Else,
            "elsif" => Self::ElseIf,
            "emb" => Self::Embed,
            "macro" => Self::Macro,
            "endmacro" => Self::EndMacro,
            "macropop" => Self::MacroPop,
            "erasemacro" => Self::EraseMacro,
            "jump" => Self::Jump,
            "call" => Self::Call,
            "return" => Self::Return,
            "pmacro" => Self::ParameterMacro,
            "erasepmacro" => Self::EraseParameterMacro,
            _ => Self::Other,
        }
    }
}

fn is_space(unit: u16) -> bool {
    matches!(unit, 0x20 | TAB)
}

pub fn text(units: &[u16]) -> Str {
    Str::from_units(units)
}

fn lowercase(name: &[u16]) -> Str {
    let lower = |unit: &u16| {
        if (0x41..=0x5a).contains(unit) {
            unit + 0x20
        } else {
            *unit
        }
    };
    Str::from_units(name.iter().map(lower).collect::<Vec<_>>())
}

impl State {
    fn at(&self, position: usize) -> u16 {
        self.line.units().get(position).copied().unwrap_or(END)
    }

    fn current(&self) -> u16 {
        self.at(self.position)
    }

    fn skip_while(&mut self, matches: impl Fn(u16) -> bool) -> usize {
        while self.current() != END && matches(self.current()) {
            self.position += 1;
        }
        self.position
    }

    fn next_line(&mut self) {
        self.go_to_line(self.line_number + 1);
    }

    fn go_to_line(&mut self, line: usize) {
        self.line_number = line;
        self.position = 0;
        self.uses_buffer = false;
    }

    fn is_active(&self) -> bool {
        self.recording.is_none() && self.conditions.excluded.is_none()
    }

    fn record(&mut self, units: &[u16]) {
        if let Some((_, content)) = &mut self.recording {
            content.extend_from_slice(units);
        }
    }

    /// タグの次へ進む。
    fn step_over(&mut self, tag: &Tag) {
        if tag.last_line > self.line_number {
            self.go_to_line(tag.last_line + 1);
        } else if tag.delimiter == END {
            self.next_line();
        } else {
            self.position += 1;
        }
    }

    /// 行の途中を `content` に置き換えて、そこから読み直す。
    fn insert(&mut self, tag: &Tag, content: &[u16], ignores_cr: bool) {
        let units = self.line.units();
        let rest = (self.position + usize::from(tag.delimiter != END)).min(units.len());
        let mut line = [&units[..tag.start], content, &units[rest..]].concat();
        if tag.delimiter == END && !ignores_cr {
            line.push(CONTINUED);
        }
        self.line = text(&line);
        self.position = tag.start;
        self.uses_buffer = true;
    }

    /// 改行や文字を読む。タグが始まるときは `None`。
    fn read_text(&mut self, ignores_cr: bool) -> Option<Step> {
        let unit = self.current();
        if !ignores_cr {
            let is_continued = unit == CONTINUED && self.at(self.position + 1) == END;
            let is_after_page =
                unit == END && self.line.units()[..self.position].ends_with(&[OPEN, b'p' as u16, CLOSE]);
            if is_continued || is_after_page {
                self.next_line();
                return Some(Step::Continue);
            }
            if unit == END {
                let mut arguments = Arguments::tag("r");
                arguments.add("eol".into(), "true".into());
                self.record(Str::from("[r eol=true]").units());
                self.next_line();
                return Some(self.output(arguments));
            }
        }
        if !self.uses_buffer && self.position == 0 && unit == COMMAND_LINE {
            return None;
        }
        let is_escaped = unit == OPEN && self.at(self.position + 1) == OPEN;
        if unit == OPEN && !is_escaped {
            return None;
        }
        match unit {
            END => {
                self.next_line();
                return Some(Step::Continue);
            }
            TAB => {
                self.position += 1;
                return Some(Step::Continue);
            }
            _ => {}
        }
        let arguments = if unit == b'\n' as u16 {
            self.record(Str::from("[r]").units());
            Arguments::tag("r")
        } else {
            self.record(if is_escaped {
                &[OPEN, OPEN]
            } else {
                std::slice::from_ref(&unit)
            });
            let mut arguments = Arguments::tag("ch");
            arguments.add("text".into(), text(&[unit]).into());
            arguments
        };
        self.position += if is_escaped { 2 } else { 1 };
        Some(self.output(arguments))
    }

    fn output(&self, arguments: Arguments) -> Step {
        if self.is_active() {
            Step::Return(arguments)
        } else {
            Step::Continue
        }
    }

    fn begin_tag(&mut self, processes_special_tags: bool) -> Result<Tag> {
        let delimiter = if !self.uses_buffer && self.position == 0 && self.current() == COMMAND_LINE {
            END
        } else {
            CLOSE
        };
        let start = self.position;
        self.position += 1;
        let name_start = self.skip_while(is_space);
        let name_end = self.skip_while(|unit| !is_space(unit) && unit != delimiter);
        if name_start == name_end {
            return Err(syntax_error());
        }
        let name = lowercase(&self.line.units()[name_start..name_end]);
        let kind = if processes_special_tags {
            Kind::new(&name.to_string())
        } else {
            Kind::Other
        };
        let mut arguments = Arguments::default();
        arguments.add(TAG_NAME.into(), name.clone().into());
        Ok(Tag {
            kind,
            name,
            arguments,
            delimiter,
            start,
            last_line: self.line_number,
            condition: true,
        })
    }

    /// 次の行へ続くタグなら、行をつなげる。
    fn join_next_line(&mut self, tag: &mut Tag) -> Result<()> {
        tag.last_line += 1;
        let scenario = self.scenario.clone().ok_or_else(syntax_error)?;
        let next = scenario.lines.get(tag.last_line).map(Str::units);
        let next = next
            .and_then(|units| units.strip_prefix(&[b';' as u16]))
            .ok_or_else(syntax_error)?;
        let units = self.line.units();
        self.line = text(&[&units[..units.len() - 1], next].concat());
        self.uses_buffer = true;
        Ok(())
    }

    fn read_attribute(&mut self, delimiter: u16) -> Result<Attribute> {
        let start = self.position;
        let end = self.skip_while(|unit| !is_space(unit) && unit != b'=' as u16 && unit != delimiter);
        let name = lowercase(&self.line.units()[start..end]);
        self.skip_while(is_space);
        if self.current() != b'=' as u16 {
            return Ok(Attribute {
                name,
                value: "true".into(),
                source: Source::Literal,
            });
        }
        self.position += 1;
        self.skip_while(is_space);
        if self.current() == END {
            return Err(syntax_error());
        }
        let mut source = match self.current() {
            ENTITY => Source::Expression,
            MACRO_ARGUMENT => Source::MacroArgument,
            _ => Source::Literal,
        };
        if source != Source::Literal {
            self.position += 1;
        }
        let quote = Some(self.current()).filter(|unit| [b'"' as u16, b'\'' as u16].contains(unit));
        if quote.is_some() {
            self.position += 1;
        }
        let mut value = Vec::new();
        let mut is_first = true;
        loop {
            let mut unit = self.current();
            let ends = quote.map_or(unit == delimiter || is_space(unit), |quote| unit == quote);
            if unit == END || ends {
                break;
            }
            if is_first && source == Source::Literal && [ENTITY, MACRO_ARGUMENT].contains(&unit) {
                source = if unit == ENTITY {
                    Source::Expression
                } else {
                    Source::MacroArgument
                };
                self.position += 1;
                is_first = false;
                continue;
            }
            is_first = false;
            if unit == ESCAPE {
                self.position += 1;
                unit = self.current();
                if unit == END {
                    return Err(syntax_error());
                }
            }
            value.push(unit);
            self.position += 1;
        }
        if delimiter != END && self.current() == END {
            return Err(syntax_error());
        }
        if quote.is_some() {
            self.position += 1;
        }
        Ok(Attribute {
            name,
            value: text(&value),
            source,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Literal,
    Expression,
    MacroArgument,
}

struct Attribute {
    name: Str,
    value: Str,
    source: Source,
}

impl Parser {
    pub fn step(&self) -> Result<Step> {
        if self.interrupted.take() {
            return Ok(Step::Return(Arguments::tag("interrupt")));
        }
        {
            let state = self.state.borrow();
            let count = state.scenario.as_ref().map_or(0, |scenario| scenario.lines.len());
            if state.line_number >= count {
                return Ok(Step::Finished);
            }
        }
        let is_line_start = {
            let state = self.state.borrow();
            !state.uses_buffer && state.position == 0
        };
        if is_line_start && !self.skip_comments_and_labels()? {
            return Ok(Step::Finished);
        }
        if let Some(step) = self.state.borrow_mut().read_text(self.ignores_cr.get()) {
            return Ok(step);
        }
        let mut tag = self
            .state
            .borrow_mut()
            .begin_tag(self.processes_special_tags.get())?;
        loop {
            let (unit, next) = {
                let mut state = self.state.borrow_mut();
                state.skip_while(is_space);
                (state.current(), state.at(state.position + 1))
            };
            if unit == tag.delimiter {
                return self.finish_tag(tag);
            }
            if unit == CONTINUED && next == END && self.multi_line_tags.get() {
                self.state.borrow_mut().join_next_line(&mut tag)?;
                continue;
            }
            if unit == END {
                return Err(syntax_error());
            }
            if unit == b'*' as u16 {
                self.add_macro_arguments(&mut tag);
                self.state.borrow_mut().position += 1;
                continue;
            }
            let attribute = self.state.borrow_mut().read_attribute(tag.delimiter)?;
            let is_active = self.state.borrow().is_active();
            if is_active || tag.kind == Kind::ElseIf {
                self.add_attribute(&mut tag, attribute)?;
            } else {
                tag.arguments.add(attribute.name, attribute.value.into());
            }
        }
    }

    /// マクロに渡された属性を、すべて渡す。
    fn add_macro_arguments(&self, tag: &mut Tag) {
        let state = self.state.borrow();
        if let Some(arguments) = state.macro_arguments.last().filter(|_| state.recording.is_none()) {
            for (name, value) in arguments.pairs() {
                if !name.eq_str(TAG_NAME) {
                    tag.arguments.add(name, value);
                }
            }
        }
    }

    fn add_attribute(&self, tag: &mut Tag, attribute: Attribute) -> Result<()> {
        if let Some(Value::Object(Some(parameters), _)) = self.parameter_macros.slot(&attribute.name) {
            for (name, value) in pairs(&parameters.into())? {
                let value = value.string()?;
                let (source, value) = match value.units().first() {
                    Some(&ENTITY) => (Source::Expression, text(&value.units()[1..])),
                    Some(&MACRO_ARGUMENT) => (Source::MacroArgument, text(&value.units()[1..])),
                    _ => (Source::Literal, value),
                };
                self.add_attribute(tag, Attribute { name, value, source })?;
            }
            return Ok(());
        }
        let value = match attribute.source {
            Source::Literal => attribute.value.into(),
            Source::Expression => {
                let value = self.evaluate(&attribute.value)?;
                if value.is_void() {
                    value
                } else {
                    value.string()?.into()
                }
            }
            Source::MacroArgument => self.macro_argument(&attribute.value),
        };
        if attribute.name.eq_str("cond") {
            tag.condition = self.evaluate(&value.string()?)?.truthy();
        } else {
            tag.arguments.add(attribute.name, value);
        }
        Ok(())
    }

    /// `名前|省略時の値` で表される、マクロに渡された属性。
    fn macro_argument(&self, value: &Str) -> Value {
        let state = self.state.borrow();
        let Some(arguments) = state.macro_arguments.last() else {
            return value.clone().into();
        };
        let units = value.units();
        let separator = units.iter().position(|unit| *unit == DEFAULT_VALUE);
        let found = arguments.get(&text(&units[..separator.unwrap_or(units.len())]).to_string());
        match separator {
            Some(separator) if found.is_void() => text(&units[separator + 1..]).into(),
            _ => found,
        }
    }

    fn finish_tag(&self, tag: Tag) -> Result<Step> {
        let is_executed = |state: &State| tag.condition && state.conditions.excluded.is_none();
        let mut macro_content = None;
        if is_executed(&self.state.borrow()) {
            if tag.kind == Kind::EndMacro {
                self.end_macro()?;
            }
            let mut state = self.state.borrow_mut();
            if state.recording.is_some() {
                let units = state.line.units();
                // `@` のタグでは、位置が行の終わりを越えている。
                let body = &units[tag.start + 1..state.position.min(units.len())];
                let body = [&[OPEN], body, &[CLOSE]].concat();
                state.record(&body);
                state.step_over(&tag);
                return Ok(Step::Continue);
            }
            macro_content = self.macros.slot(&tag.name).filter(|content| !content.is_void());
        }
        if tag.kind == Kind::Other && macro_content.is_none() {
            let mut state = self.state.borrow_mut();
            state.step_over(&tag);
            let is_returned = is_executed(&state);
            return Ok(if is_returned {
                Step::Return(tag.arguments)
            } else {
                Step::Continue
            });
        }
        if self.change_condition(&tag)? {
            self.state.borrow_mut().step_over(&tag);
            return Ok(Step::Continue);
        }
        if is_executed(&self.state.borrow()) {
            match (tag.kind, macro_content) {
                (Kind::Other, Some(content)) => {
                    let content = content.string()?;
                    let mut state = self.state.borrow_mut();
                    state.insert(&tag, content.units(), self.ignores_cr.get());
                    state.macro_arguments.push(tag.arguments);
                    return Ok(Step::Continue);
                }
                (Kind::Embed, _) => {
                    let content = self.evaluate_argument(&tag.arguments)?.string()?;
                    let escape = tag.arguments.get("escape");
                    let is_escaped = escape.is_void() || escape.truthy();
                    let double = |unit: &u16| {
                        if is_escaped && *unit == OPEN {
                            vec![OPEN; 2]
                        } else {
                            vec![*unit]
                        }
                    };
                    let content: Vec<u16> = content.units().iter().flat_map(double).collect();
                    self.state
                        .borrow_mut()
                        .insert(&tag, &content, self.ignores_cr.get());
                    return Ok(Step::Continue);
                }
                _ if self.execute(&tag)? => return Ok(Step::Continue),
                _ => {}
            }
        }
        self.state.borrow_mut().step_over(&tag);
        Ok(Step::Continue)
    }

    fn end_macro(&self) -> Result<()> {
        let (name, mut content) = self
            .state
            .borrow_mut()
            .recording
            .take()
            .ok_or_else(syntax_error)?;
        content.extend_from_slice(Str::from("[macropop]").units());
        self.macros.put(name, text(&content).into(), 0);
        Ok(())
    }

    fn evaluate_argument(&self, arguments: &Arguments) -> Result<Value> {
        let expression = arguments.text("exp")?;
        if expression.is_empty() {
            return Err(syntax_error());
        }
        self.evaluate(&expression)
    }

    /// `if` の仲間を処理する。それで終わるタグなら真。
    fn change_condition(&self, tag: &Tag) -> Result<bool> {
        match tag.kind {
            Kind::If | Kind::Ignore => {
                let excluded = self.state.borrow().conditions.excluded;
                {
                    let conditions = &mut self.state.borrow_mut().conditions;
                    conditions.level += 1;
                    conditions.executed_stack.push(false);
                    conditions.excluded_stack.push(excluded);
                }
                if excluded.is_none() {
                    let holds =
                        self.evaluate_argument(&tag.arguments)?.truthy() != (tag.kind == Kind::Ignore);
                    self.state.borrow_mut().conditions.choose(holds);
                }
            }
            Kind::Else | Kind::ElseIf => {
                let (is_executed, is_own) = {
                    let conditions = &self.state.borrow().conditions;
                    (
                        conditions.executed_stack.last().copied(),
                        conditions.excluded == Some(conditions.level),
                    )
                };
                match is_executed {
                    Some(true) => {
                        let conditions = &mut self.state.borrow_mut().conditions;
                        conditions.excluded = Some(conditions.level);
                    }
                    Some(false) if is_own => {
                        let holds =
                            tag.kind == Kind::Else || self.evaluate_argument(&tag.arguments)?.truthy();
                        self.state.borrow_mut().conditions.choose(holds);
                    }
                    _ => {}
                }
            }
            Kind::EndIf => {
                let conditions = &mut self.state.borrow_mut().conditions;
                if let Some(excluded) = conditions.excluded_stack.pop() {
                    conditions.excluded = excluded;
                }
                conditions.executed_stack.pop();
                conditions.level = conditions.level.saturating_sub(1);
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    /// 解析器が自分で処理するタグ。読む場所を移したときは真。
    fn execute(&self, tag: &Tag) -> Result<bool> {
        let name = || tag.arguments.text("name");
        match tag.kind {
            Kind::Jump | Kind::Call | Kind::Return => {
                let event = match tag.kind {
                    Kind::Jump => "onJump",
                    Kind::Call => "onCall",
                    _ => "onReturn",
                };
                let answer = self.notify(event, &[tag.arguments.dictionary().clone().into()])?;
                if answer.is_some_and(|answer| !answer.truthy()) {
                    return Ok(false);
                }
                let (storage, target) = (tag.arguments.text("storage")?, tag.arguments.text("target")?);
                match tag.kind {
                    Kind::Return => self.return_to(&storage, &target)?,
                    Kind::Call => {
                        self.state.borrow_mut().step_over(tag);
                        self.push_call();
                        self.go_to(&storage, &target)?;
                    }
                    _ => self.go_to(&storage, &target)?,
                }
                return Ok(true);
            }
            Kind::Macro => {
                let name = lowercase(name()?.units());
                if name.is_empty() {
                    return Err(syntax_error());
                }
                self.state.borrow_mut().recording = Some((name, Vec::new()));
            }
            Kind::MacroPop => {
                self.state
                    .borrow_mut()
                    .macro_arguments
                    .pop()
                    .ok_or_else(syntax_error)?;
            }
            Kind::EraseMacro => super::erase(&self.macros, &name()?)?,
            Kind::EraseParameterMacro => super::erase(&self.parameter_macros, &name()?)?,
            Kind::ParameterMacro => {
                let mut parameters = Arguments::default();
                for (name, value) in tag.arguments.pairs() {
                    if !name.eq_str("name") && !name.eq_str(TAG_NAME) {
                        parameters.add(name, value);
                    }
                }
                self.parameter_macros
                    .put(name()?, parameters.to_array().into(), 0);
            }
            _ => {}
        }
        Ok(false)
    }
}
