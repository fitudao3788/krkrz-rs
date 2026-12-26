//! 値と、その値を表す式との変換。

use crate::{Error, Object, Result, Str, Value, object::flag};

pub fn escape(text: &Str) -> Str {
    let mut output = Vec::with_capacity(text.len());
    let mut after_hex = false;
    for &unit in text.units() {
        let short = match unit {
            0x07 => Some("\\a"),
            0x08 => Some("\\b"),
            0x0c => Some("\\f"),
            0x0a => Some("\\n"),
            0x0d => Some("\\r"),
            0x09 => Some("\\t"),
            0x0b => Some("\\v"),
            0x5c => Some("\\\\"),
            0x27 => Some("\\'"),
            0x22 => Some("\\\""),
            _ => None,
        };
        let is_hex_digit = char::from_u32(unit.into()).is_some_and(|digit| digit.is_ascii_hexdigit());
        if let Some(short) = short {
            output.extend(short.encode_utf16());
            after_hex = false;
        } else if unit < 0x20 || (after_hex && is_hex_digit) {
            output.extend(format!("\\x{unit:02x}").encode_utf16());
            after_hex = true;
        } else {
            output.push(unit);
            after_hex = false;
        }
    }
    Str::from_units(output)
}

fn real_expression(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    if value == 0.0 {
        return format!("{sign}0.0");
    }
    let bits = value.to_bits();
    let exponent = (bits >> 52 & 0x7ff) as i64 - 1023;
    format!("{sign}0x1.{:013X}p{exponent}", bits & ((1 << 52) - 1))
}

/// 値を、読み込み直せる式にする。`newline` は改行の文字列。
pub fn to_expression(value: &Value, newline: &str) -> Result<Vec<u16>> {
    let mut output = Vec::new();
    write(value, newline, "", &mut Vec::new(), &mut output)?;
    Ok(output)
}

fn write(
    value: &Value,
    newline: &str,
    indent: &str,
    stack: &mut Vec<Object>,
    output: &mut Vec<u16>,
) -> Result<()> {
    let mut put = |text: &str| output.extend(text.encode_utf16());
    match value {
        Value::Void => put("void"),
        Value::Integer(value) => put(&value.to_string()),
        Value::Real(value) => {
            let shown = Value::Real(*value).to_display();
            put(&format!("{} /* {shown} */", real_expression(*value)));
        }
        Value::String(text) => {
            put("\"");
            output.extend(escape(text).units());
            output.push(0x22);
        }
        Value::Octet(bytes) => {
            put("<% ");
            for byte in bytes.iter() {
                put(&format!("{byte:02x} "));
            }
            put("%>");
        }
        Value::Object(None, _) => put("null"),
        Value::Object(Some(object), _) => {
            if stack.contains(object) {
                put("null /* object recursion detected */");
                return Ok(());
            }
            let inner = format!("{indent} ");
            if let Some(items) = object.items() {
                put(&format!("(const) [{newline}"));
                stack.push(object.clone());
                let items = items.borrow().clone();
                for (index, item) in items.iter().enumerate() {
                    output.extend(inner.encode_utf16());
                    write(item, newline, &inner, stack, output)?;
                    if index + 1 < items.len() {
                        output.push(0x2c);
                    }
                    output.extend(newline.encode_utf16());
                }
            } else if object.is_dictionary() {
                put(&format!("(const) %[{newline}"));
                stack.push(object.clone());
                let members = object.members();
                for (index, (name, item)) in members.iter().enumerate() {
                    output.extend(inner.encode_utf16());
                    output.push(0x22);
                    output.extend(escape(name).units());
                    output.extend("\" => ".encode_utf16());
                    write(item, newline, &inner, stack, output)?;
                    if index + 1 < members.len() {
                        output.push(0x2c);
                    }
                    output.extend(newline.encode_utf16());
                }
            } else {
                put(&format!("null /* (object) \"{}\" */", value.to_display()));
                return Ok(());
            }
            stack.pop();
            output.extend(format!("{indent}]").encode_utf16());
        }
    }
    Ok(())
}

/// 配列と辞書を、入れ子の中身ごと複製する。
pub fn copy_structure(value: &Value) -> Result<Value> {
    copy(value, &mut Vec::new())
}

fn copy(value: &Value, stack: &mut Vec<Object>) -> Result<Value> {
    let Some(object) = value.as_object() else {
        return Ok(value.clone());
    };
    if object.items().is_none() && !object.is_dictionary() {
        return Ok(value.clone());
    }
    if stack.contains(object) {
        return Ok(Value::NULL);
    }
    stack.push(object.clone());
    let copied = if let Some(items) = object.items() {
        let items = items.borrow().clone();
        Object::array(
            items
                .iter()
                .map(|item| copy(item, stack))
                .collect::<Result<_>>()?,
        )
    } else {
        let dictionary = Object::dictionary();
        for (name, item) in object.members() {
            dictionary.put(name, copy(&item, stack)?, flag::IGNORE_PROPERTY);
        }
        dictionary
    };
    stack.pop();
    Ok(copied.into())
}

/// `assignStruct`
pub fn assign_structure(target: &Object, source: &Value) -> Result<()> {
    let copied = copy_structure(source)?;
    let copied = copied.object()?;
    if let Some(items) = target.items() {
        let copied = copied
            .items()
            .map(|items| items.borrow().clone())
            .unwrap_or_default();
        let previous = items.replace(copied);
        drop(previous);
    } else {
        target.clear_members();
        for (name, value) in copied.members() {
            target.put(name, value, 0);
        }
    }
    Ok(())
}

const BINARY_SIGNATURE: &[u8] = b"KBAD100\0";

/// バイナリー形式で保存した構造を読む。違う形式なら `None`。
pub fn read_binary(bytes: &[u8]) -> Result<Option<Value>> {
    let Some(rest) = bytes.strip_prefix(BINARY_SIGNATURE) else {
        return Ok(None);
    };
    let mut reader = BinaryReader { bytes: rest };
    reader.value().map(Some)
}

/// 読み込み直せるバイナリー形式にする。
pub fn to_binary(value: &Value) -> Vec<u8> {
    let mut output = BINARY_SIGNATURE.to_vec();
    write_binary(value, &mut Vec::new(), &mut output);
    output
}

/// 長さと、それを表す種類の番号。`fixed` は、長さを種類に含められる場合の最初の番号と最大の長さ。
fn put_length(output: &mut Vec<u8>, length: usize, fixed: (u8, usize), kinds: [Option<u8>; 3]) {
    let bytes = (length as u32).to_le_bytes();
    match kinds {
        _ if length <= fixed.1 => output.push(fixed.0 + length as u8),
        [Some(kind), ..] if length <= 0xff => output.extend([kind, bytes[0]]),
        [_, Some(kind), _] if length <= 0xffff => output.extend([kind, bytes[0], bytes[1]]),
        [.., kind] => {
            output.extend(kind);
            output.extend(bytes);
        }
    }
}

fn write_binary(value: &Value, stack: &mut Vec<Object>, output: &mut Vec<u8>) {
    let put_text = |text: &Str, output: &mut Vec<u8>| {
        put_length(
            output,
            text.len(),
            (0xa0, 0x1f),
            [Some(0xc4), Some(0xc5), Some(0xc6)],
        );
        output.extend(text.units().iter().flat_map(|unit| unit.to_le_bytes()));
    };
    match value {
        Value::Void => output.push(0xc1),
        &Value::Integer(value) => {
            let bytes = value.to_le_bytes();
            let (kind, size) = match value {
                0..=0x7f => return output.push(value as u8),
                0x80..=0xff => (0xcc, 1),
                0x100..=0xffff => (0xcd, 2),
                0x1_0000..=0xffff_ffff => (0xce, 4),
                0x1_0000_0000.. => (0xcf, 8),
                -0x80..0 => (0xd0, 1),
                -0x8000..-0x80 => (0xd1, 2),
                -0x8000_0000..-0x8000 => (0xd2, 4),
                _ => (0xd3, 8),
            };
            output.push(kind);
            output.extend(&bytes[..size]);
        }
        Value::Real(value) => {
            output.push(0xcb);
            output.extend(value.to_le_bytes());
        }
        Value::String(text) => put_text(text, output),
        Value::Octet(bytes) => {
            put_length(output, bytes.len(), (0xd4, 5), [None, Some(0xda), Some(0xdb)]);
            output.extend(bytes.iter());
        }
        Value::Object(None, _) => output.push(0xc0),
        Value::Object(Some(object), _) if stack.contains(object) => output.push(0xc0),
        Value::Object(Some(object), _) => {
            stack.push(object.clone());
            if let Some(items) = object.items() {
                let items = items.borrow().clone();
                put_length(output, items.len(), (0x90, 0x0f), [None, Some(0xdc), Some(0xdd)]);
                items.iter().for_each(|item| write_binary(item, stack, output));
            } else if object.is_dictionary() {
                let members = object.members();
                put_length(
                    output,
                    members.len(),
                    (0x80, 0x0f),
                    [None, Some(0xde), Some(0xdf)],
                );
                for (name, item) in members {
                    put_text(&name, output);
                    write_binary(&item, stack, output);
                }
            } else {
                output.push(0xc0);
            }
            stack.pop();
        }
    }
}

/// MessagePack に似た形式。
struct BinaryReader<'a> {
    bytes: &'a [u8],
}

impl BinaryReader<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8]> {
        let (taken, rest) = self
            .bytes
            .split_at_checked(count)
            .ok_or_else(|| Error::message("保存された構造が壊れています"))?;
        self.bytes = rest;
        Ok(taken)
    }

    fn unsigned(&mut self, size: usize) -> Result<u64> {
        Ok(self
            .take(size)?
            .iter()
            .rev()
            .fold(0, |value, &byte| value << 8 | u64::from(byte)))
    }

    fn text(&mut self, length: usize) -> Result<Value> {
        let bytes = self.take(length * 2)?;
        Ok(Str::from_units(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|unit| u16::from_le_bytes(*unit))
                .collect::<Vec<_>>(),
        )
        .into())
    }

    fn array(&mut self, count: usize) -> Result<Value> {
        Ok(Object::array((0..count).map(|_| self.value()).collect::<Result<_>>()?).into())
    }

    fn map(&mut self, count: usize) -> Result<Value> {
        let dictionary = Object::dictionary();
        for _ in 0..count {
            let name = self.value()?.string()?;
            dictionary.put(name, self.value()?, 0);
        }
        Ok(dictionary.into())
    }

    fn value(&mut self) -> Result<Value> {
        let kind = self.take(1)?[0];
        Ok(match kind {
            0x00..=0x7f => Value::Integer(kind.into()),
            0x80..=0x8f => self.map(usize::from(kind & 0x0f))?,
            0x90..=0x9f => self.array(usize::from(kind & 0x0f))?,
            0xa0..=0xbf => self.text(usize::from(kind & 0x1f))?,
            0xc0 => Value::NULL,
            0xc1 => Value::Void,
            0xc2 => true.into(),
            0xc3 => false.into(),
            0xc4..=0xc6 => {
                let length = self.unsigned(1 << (kind - 0xc4))? as usize;
                self.text(length)?
            }
            0xca => Value::Real(f32::from_bits(self.unsigned(4)? as u32).into()),
            0xcb => Value::Real(f64::from_bits(self.unsigned(8)?)),
            0xcc..=0xcf => Value::Integer(self.unsigned(1 << (kind - 0xcc))? as i64),
            0xd0 => Value::Integer((self.unsigned(1)? as i8).into()),
            0xd1 => Value::Integer((self.unsigned(2)? as i16).into()),
            0xd2 => Value::Integer((self.unsigned(4)? as i32).into()),
            0xd3 => Value::Integer(self.unsigned(8)? as i64),
            0xd4..=0xd9 => Value::Octet(self.take(usize::from(kind - 0xd4))?.into()),
            0xda | 0xdb => {
                let length = self.unsigned(2 << (kind - 0xda))? as usize;
                Value::Octet(self.take(length)?.into())
            }
            0xdc | 0xdd => {
                let count = self.unsigned(2 << (kind - 0xdc))? as usize;
                self.array(count)?
            }
            0xde | 0xdf => {
                let count = self.unsigned(2 << (kind - 0xde))? as usize;
                self.map(count)?
            }
            0xe0..=0xff => Value::Integer((kind as i8).into()),
            _ => return Err(Error::message("保存された構造が壊れています")),
        })
    }
}
