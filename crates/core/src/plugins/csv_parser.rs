//! `csvParser.dll`

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use krkrz_tjs2::{Call, ClassBuilder, Native, Object, Result, Str, Value};

use crate::{engine::engine, text};

const QUOTE: u16 = b'"' as u16;

struct Parser {
    /// `doLine` を受け取る相手。
    target: RefCell<Option<Value>>,
    separator: Cell<u16>,
    newline: RefCell<Str>,
    rest: RefCell<Option<Lines>>,
    line_number: Cell<i64>,
}

impl Native for Parser {
    fn invalidate(&self) {
        self.target.take();
        self.rest.take();
    }
}

struct Lines {
    text: Vec<u16>,
    position: usize,
}

impl Iterator for Lines {
    type Item = Vec<u16>;

    fn next(&mut self) -> Option<Vec<u16>> {
        let rest = self.text.get(self.position..).filter(|rest| !rest.is_empty())?;
        let length = rest
            .iter()
            .position(|unit| matches!(unit, 0x0a | 0x0d))
            .unwrap_or(rest.len());
        let is_pair = rest[length..].starts_with(&[0x0d, 0x0a]);
        self.position += length + if is_pair { 2 } else { 1 };
        Some(rest[..length].to_vec())
    }
}

impl Parser {
    fn start(&self, text: Vec<u16>) {
        self.rest.replace(Some(Lines { text, position: 0 }));
        self.line_number.set(0);
    }

    fn next(&self) -> Option<Value> {
        let mut rest = self.rest.borrow_mut();
        let lines = rest.as_mut()?;
        let Some(line) = lines.next() else {
            *rest = None;
            return None;
        };
        self.line_number.set(self.line_number.get() + 1);
        let fields = split(line, self.separator.get(), self.newline.borrow().units(), lines);
        Some(
            Object::array(
                fields
                    .into_iter()
                    .map(|field| Str::from_units(field).into())
                    .collect(),
            )
            .into(),
        )
    }
}

/// 引用符の中で行が終わったら、`lines` から続きを足す。
fn split(mut line: Vec<u16>, separator: u16, newline: &[u16], lines: &mut Lines) -> Vec<Vec<u16>> {
    let mut fields = Vec::new();
    if line.is_empty() {
        return fields;
    }
    let mut position = 0;
    loop {
        let mut field = Vec::new();
        if line.get(position) == Some(&QUOTE) {
            position += 1;
            loop {
                match line.get(position) {
                    Some(&QUOTE) if line.get(position + 1) == Some(&QUOTE) => {
                        field.push(QUOTE);
                        position += 2;
                    }
                    Some(&QUOTE) => {
                        position += 1;
                        break;
                    }
                    Some(&unit) => {
                        field.push(unit);
                        position += 1;
                    }
                    None => {
                        field.extend(newline);
                        let Some(next) = lines.next() else { break };
                        line.extend(next);
                    }
                }
            }
        }
        while let Some(&unit) = line.get(position).filter(|unit| **unit != separator) {
            field.push(unit);
            position += 1;
        }
        fields.push(field);
        position += 1;
        if position >= line.len() {
            return fields;
        }
    }
}

fn this(call: &Call) -> Result<Rc<Parser>> {
    call.native()
}

fn open(call: &Call) -> Result<()> {
    let bytes = engine().storage.borrow_mut().read(&call.get::<String>(0)?)?;
    this(call)?.start(text::decode(&bytes)?);
    Ok(())
}

fn parse(call: &Call) -> Result<Value> {
    let this = this(call)?;
    let target = this
        .target
        .borrow()
        .clone()
        .unwrap_or_else(|| call.this.cloned().into());
    let target = target.object()?.clone();
    if target
        .get("doLine")
        .is_ok_and(|function| function.as_object().is_some())
    {
        while let Some(fields) = this.next() {
            target.call("doLine", &[fields, this.line_number.get().into()])?;
        }
    }
    Ok(Value::Void)
}

pub fn register(global: &Object) {
    ClassBuilder::new("CSVParser", |object| {
        object.attach(Rc::new(Parser {
            target: RefCell::default(),
            separator: Cell::new(b','.into()),
            newline: RefCell::new("\r\n".into()),
            rest: RefCell::default(),
            line_number: Cell::default(),
        }));
    })
    .constructor(|call| {
        let this = this(call)?;
        this.target.replace(
            call.given(0)
                .filter(|target| target.as_object().is_some())
                .cloned(),
        );
        this.separator.set(match call.given(1) {
            Some(Value::String(text)) => text.units().first().copied().unwrap_or(b','.into()),
            _ => call.get_or::<i64>(1, b','.into())? as u16,
        });
        this.newline.replace(call.get_or(2, "\r\n".into())?);
        Ok(Value::Void)
    })
    .method("init", |call| {
        call.require(1)?;
        this(call)?.start(call.arg(0).string()?.units().to_vec());
        Ok(Value::Void)
    })
    .method("initStorage", |call| open(call).map(|()| Value::Void))
    .method("getNextLine", |call| Ok(this(call)?.next().unwrap_or_default()))
    .method("parse", |call| {
        if !call.args.is_empty() {
            this(call)?.start(call.arg(0).string()?.units().to_vec());
        }
        parse(call)
    })
    .method("parseStorage", |call| {
        open(call)?;
        parse(call)
    })
    .getter("currentLineNumber", |call| {
        Ok(this(call)?.line_number.get().into())
    })
    .register(global);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_fields_over_lines() {
        let text = "a,\"b,\"\"c\"\"\",\"d\r\ne\",f\r\n\r\nlast"
            .encode_utf16()
            .collect();
        let mut lines = Lines { text, position: 0 };
        let mut rows = Vec::new();
        while let Some(line) = lines.next() {
            let fields = split(line, b','.into(), &[0x0a], &mut lines);
            rows.push(
                fields
                    .iter()
                    .map(|field| String::from_utf16_lossy(field))
                    .collect::<Vec<_>>(),
            );
        }
        assert_eq!(rows, [vec!["a", "b,\"c\"", "d\ne", "f"], vec![], vec!["last"]]);
    }
}
