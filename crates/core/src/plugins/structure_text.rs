//! `saveStruct.dll` と `json.dll`。配列や辞書を文字列にする。

use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Str, Value, evaluate, to_expression};

use crate::{engine::engine, text};

const INDENT: u32 = 1;
const CONSTANT: u32 = 2;
const SORT: u32 = 4;
const NO_PREFIX: u32 = 1 << 10;
const NO_ARRAY_INDENT: u32 = 1 << 11;

struct Writer {
    output: Vec<u16>,
    newline: &'static str,
    depth: usize,
    options: u32,
}

impl Writer {
    fn new(newline: i64, options: u32) -> Self {
        Self {
            output: Vec::new(),
            newline: if newline == 0 { "\r\n" } else { "\n" },
            depth: 0,
            options,
        }
    }

    fn put(&mut self, text: &str) {
        self.output.extend(text.encode_utf16());
    }

    fn line(&mut self) {
        self.put(self.newline);
        self.output
            .extend(std::iter::repeat_n(u16::from(b' '), self.depth));
    }

    fn has(&self, option: u32) -> bool {
        self.options & option != 0
    }

    /// 要素を `,` で区切って囲む。
    fn list<T>(
        &mut self,
        items: Vec<T>,
        (open, close): (&str, &str),
        (breaks, indents): (bool, bool),
        mut item: impl FnMut(&mut Self, T) -> Result<()>,
    ) -> Result<()> {
        self.put(open);
        self.depth += usize::from(indents);
        if indents {
            self.line();
        }
        for (index, value) in items.into_iter().enumerate() {
            if index > 0 {
                self.put(",");
                if breaks {
                    self.line();
                }
            }
            item(self, value)?;
        }
        self.depth -= usize::from(indents);
        if indents {
            self.line();
        }
        self.put(close);
        Ok(())
    }

    fn structure(&mut self, value: &Value) -> Result<()> {
        let Some(object) = value.as_object() else {
            let prefix = match value {
                Value::Integer(_) => "int ",
                Value::Real(_) => "real ",
                _ => "",
            };
            if !self.has(CONSTANT | NO_PREFIX) {
                self.put(prefix);
            }
            self.output.extend(to_expression(value, "")?);
            return Ok(());
        };
        if self.has(CONSTANT) {
            self.put("(const)");
        }
        if let Some(items) = object.items() {
            let items = items.borrow().clone();
            let indents = self.has(INDENT) && !self.has(NO_ARRAY_INDENT) && !items.is_empty();
            return self.list(items, ("[", "]"), (indents, indents), |writer, item| {
                writer.structure(&item)
            });
        }
        let mut members = object.members();
        if self.has(SORT) {
            members.sort_by(|(a, _), (b, _)| a.units().cmp(b.units()));
        }
        let indents = self.has(INDENT) && !members.is_empty();
        self.list(members, ("%[", "]"), (true, indents), |writer, (name, item)| {
            writer.output.extend(to_expression(&name.into(), "")?);
            writer.put("=>");
            writer.structure(&item)
        })
    }

    fn json(&mut self, value: &Value) -> Result<()> {
        match value {
            Value::String(text) => self.json_string(text),
            Value::Integer(_) | Value::Real(_) => {
                let text = value.string()?.to_string();
                self.put(text.trim_start_matches('+'));
            }
            Value::Object(Some(object), _) => {
                if let Some(items) = object.items() {
                    let items = items.borrow().clone();
                    return self.list(items, ("[", "]"), (true, true), |writer, item| writer.json(&item));
                }
                return self.list(
                    object.members(),
                    ("{", "}"),
                    (true, true),
                    |writer, (name, item)| {
                        writer.json_string(&name);
                        writer.put(":");
                        writer.json(&item)
                    },
                );
            }
            _ => self.put("null"),
        }
        Ok(())
    }

    fn json_string(&mut self, text: &Str) {
        self.put("\"");
        for &unit in text.units() {
            match unit {
                0x22 => self.put("\\\""),
                0x5c => self.put("\\\\"),
                0x08 => self.put("\\b"),
                0x0c => self.put("\\f"),
                0x0a => self.put("\\n"),
                0x0d => self.put("\\r"),
                0x09 => self.put("\\t"),
                0..0x20 => self.put(&format!("\\u{unit:04x}")),
                _ => self.output.push(unit),
            }
        }
        self.put("\"");
    }
}

/// UTF-8 でなければ、原作と同じ Shift_JIS で書く。
fn save(name: &str, content: &[u16], is_utf8: bool) -> Result<Value> {
    let bytes = if is_utf8 {
        String::from_utf16_lossy(content).into_bytes()
    } else {
        text::encode_shift_jis(content)
    };
    engine().storage.borrow_mut().write(name, &bytes)?;
    Ok(Value::Void)
}

fn save_structure(call: &Call) -> Result<Value> {
    call.require(1)?;
    let mut writer = Writer::new(call.get_or(2, 0)?, call.get_or(3, 0)?);
    writer.structure(&call.this()?.clone().into())?;
    save(&call.get::<String>(0)?, &writer.output, call.get_or(1, false)?)
}

fn structure_text(value: &Value, call: &Call, start: usize, default_options: u32) -> Result<Value> {
    let mut writer = Writer::new(call.get_or(start, 1)?, call.get_or(start + 1, default_options)?);
    writer.structure(value)?;
    Ok(Str::from_units(writer.output).into())
}

fn own_structure_text(call: &Call) -> Result<Value> {
    structure_text(&call.this()?.clone().into(), call, 0, 0)
}

fn save_lines(call: &Call) -> Result<Value> {
    call.require(1)?;
    let newline = if call.get_or::<i64>(2, 0)? == 0 {
        "\r\n"
    } else {
        "\n"
    };
    let items = call
        .this()?
        .items()
        .map(|items| items.borrow().clone())
        .unwrap_or_default();
    let mut content = Vec::new();
    for item in items {
        content.extend(item.string()?.units());
        content.extend(newline.encode_utf16());
    }
    save(&call.get::<String>(0)?, &content, call.get_or(1, false)?)
}

pub fn register_structure(global: &Object) {
    ClassBuilder::extend(global, "Array")
        .method("save2", save_lines)
        .method("saveStruct2", save_structure)
        .method("toStructString", own_structure_text);
    ClassBuilder::extend(global, "Dictionary")
        .static_method("saveStruct2", save_structure)
        .static_method("toStructString", own_structure_text);
    ClassBuilder::extend(global, "Scripts").static_method("toStructString", |call| {
        structure_text(call.arg(0), call, 1, INDENT | SORT)
    });
    for (name, value) in [
        ("ssoIndent", INDENT),
        ("ssoConst", CONSTANT),
        ("ssoSort", SORT),
        ("ssoHidden", 8),
    ] {
        global.define(name, value.into());
    }
}

/// JSON を読む。キーの引用符の省略、コメント、`=>` による対応づけも受け付ける。
struct Json<'a> {
    text: &'a [u16],
    position: usize,
}

fn invalid_json() -> Error {
    Error::message("JSON の書き方が正しくありません")
}

impl Json<'_> {
    fn unit(&self) -> Option<char> {
        self.text
            .get(self.position)
            .map(|unit| char::from_u32((*unit).into()).unwrap_or('\u{fffd}'))
    }

    fn peek(&mut self) -> Option<char> {
        loop {
            match self.unit()? {
                '#' => self.skip_line(),
                '/' if self.text.get(self.position + 1) == Some(&(b'/' as u16)) => self.skip_line(),
                '/' if self.text.get(self.position + 1) == Some(&(b'*' as u16)) => {
                    let rest = &self.text[self.position + 2..];
                    let end = rest
                        .windows(2)
                        .position(|pair| pair == [b'*' as u16, b'/' as u16]);
                    self.position += end.map_or(rest.len() + 2, |end| end + 4);
                }
                '\u{feff}' | '\0'..=' ' => self.position += 1,
                other => return Some(other),
            }
        }
    }

    fn skip_line(&mut self) {
        while self.unit().is_some_and(|unit| unit != '\n' && unit != '\r') {
            self.position += 1;
        }
    }

    fn take(&mut self, expected: char) -> bool {
        let found = self.peek() == Some(expected);
        self.position += usize::from(found);
        found
    }

    fn quoted(&mut self, quote: char) -> Result<Value> {
        self.position += 1;
        let mut output = Vec::new();
        loop {
            let unit = *self.text.get(self.position).ok_or_else(invalid_json)?;
            self.position += 1;
            if unit == quote as u16 {
                return Ok(Str::from_units(output).into());
            }
            if unit != b'\\' as u16 {
                output.push(unit);
                continue;
            }
            let escaped = self.unit().ok_or_else(invalid_json)?;
            self.position += 1;
            let digits = match escaped {
                'u' => 4,
                'x' => 2,
                _ => 0,
            };
            if digits > 0 {
                let code = self
                    .text
                    .get(self.position..self.position + digits)
                    .ok_or_else(invalid_json)?;
                self.position += digits;
                output.push(
                    u16::from_str_radix(&String::from_utf16_lossy(code), 16).map_err(|_| invalid_json())?,
                );
                continue;
            }
            output.push(match escaped {
                'b' => 0x08,
                't' => 0x09,
                'n' => 0x0a,
                'f' => 0x0c,
                'r' => 0x0d,
                other => other as u16,
            });
        }
    }

    fn word(&mut self) -> Result<Value> {
        let start = self.position;
        while self
            .unit()
            .is_some_and(|unit| unit >= ' ' && !",:]}/\\\"[{;=#".contains(unit))
        {
            self.position += 1;
        }
        let word = String::from_utf16_lossy(&self.text[start..self.position]);
        let word = word.trim();
        Ok(match word {
            "" => return Err(invalid_json()),
            "true" => true.into(),
            "false" => false.into(),
            "null" => Value::Void,
            _ => match (word.parse::<i64>(), word.parse::<f64>()) {
                (Ok(number), _) => number.into(),
                (_, Ok(number)) => number.into(),
                _ if word.starts_with("0x") => evaluate(&word.into(), "json", None)?,
                _ => word.into(),
            },
        })
    }

    fn value(&mut self) -> Result<Value> {
        match self.peek().ok_or_else(invalid_json)? {
            quote @ ('"' | '\'') => self.quoted(quote),
            '{' => {
                self.position += 1;
                let dictionary = Object::dictionary();
                while !self.take('}') {
                    let key = self.value()?.string()?;
                    if self.take('=') {
                        self.take('>');
                    } else if !self.take(':') {
                        return Err(invalid_json());
                    }
                    dictionary.put(key, self.value()?, 0);
                    if !self.take(',') && !self.take(';') && self.peek() != Some('}') {
                        return Err(invalid_json());
                    }
                }
                Ok(dictionary.into())
            }
            '[' => {
                self.position += 1;
                let mut items = Vec::new();
                while !self.take(']') {
                    items.push(if matches!(self.peek(), Some(',' | ';')) {
                        Value::Void
                    } else {
                        self.value()?
                    });
                    if !self.take(',') && !self.take(';') && self.peek() != Some(']') {
                        return Err(invalid_json());
                    }
                }
                Ok(Object::array(items).into())
            }
            _ => self.word(),
        }
    }
}

fn json_text(value: &Value, newline: i64) -> Result<Vec<u16>> {
    let mut writer = Writer::new(newline, 0);
    writer.json(value)?;
    Ok(writer.output)
}

pub fn register_json(global: &Object) {
    ClassBuilder::extend(global, "Scripts")
        .static_method("evalJSON", |call| {
            Json {
                text: call.arg(0).string()?.units(),
                position: 0,
            }
            .value()
        })
        .static_method("evalJSONStorage", |call| {
            let bytes = engine().storage.borrow_mut().read(&call.get::<String>(0)?)?;
            Json {
                text: &text::decode(&bytes)?,
                position: 0,
            }
            .value()
        })
        .static_method("toJSONString", |call| {
            Ok(Str::from_units(json_text(call.arg(0), call.get_or(1, 0)?)?).into())
        })
        .static_method("saveJSON", |call| {
            call.require(2)?;
            save(
                &call.get::<String>(0)?,
                &json_text(call.arg(1), call.get_or(3, 0)?)?,
                call.get_or(2, false)?,
            )
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(source: &str) -> String {
        krkrz_tjs2::initialize();
        let units: Vec<u16> = source.encode_utf16().collect();
        let value = Json {
            text: &units,
            position: 0,
        }
        .value()
        .unwrap();
        String::from_utf16_lossy(&json_text(&value, 1).unwrap())
    }

    #[test]
    fn reads_and_writes_json() {
        assert_eq!(
            round_trip(r#"{"a": [1, -2.5, "x\"\u3042", null, true]}"#),
            "{\n \"a\":[\n  1,\n  -2.5,\n  \"x\\\"あ\",\n  null,\n  1\n ]\n}"
        );
        assert_eq!(round_trip("// c\n{ key => 'v', }"), "{\n \"key\":\"v\"\n}");
        assert_eq!(round_trip("[]"), "[\n \n]");
    }
}
