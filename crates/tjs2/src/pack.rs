//! `Array.pack` と `octet.unpack`。Perl の pack に似た書式で、値とバイト列を変換する。

use crate::{Error, Object, Result, Str, Value};

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

struct Field {
    kind: char,
    /// `*` なら `None`。残りすべてを表す。
    count: Option<usize>,
}

fn parse(template: &str) -> Result<Vec<Field>> {
    let mut letters = template.chars().peekable();
    let mut fields = Vec::new();
    while let Some(kind) = letters.next() {
        if !"aAbBcCdfhHiIlLnNpPsSvVuwxX@m".contains(kind) {
            return Err(Error::message(format!(
                "pack / unpack の書式に使えない文字です: {kind}"
            )));
        }
        if letters.next_if_eq(&'*').is_some() {
            fields.push(Field { kind, count: None });
            continue;
        }
        let mut digits = String::new();
        while let Some(digit) = letters.next_if(char::is_ascii_digit) {
            digits.push(digit);
        }
        let count = if digits.is_empty() {
            1
        } else {
            digits
                .parse()
                .map_err(|_| Error::message("pack / unpack の長さが大きすぎます"))?
        };
        fields.push(Field {
            kind,
            count: Some(count),
        });
    }
    Ok(fields)
}

/// 数値 1 つのバイト数。数値でなければ `None`。
fn number_size(kind: char) -> Option<usize> {
    Some(match kind {
        'c' | 'C' => 1,
        's' | 'S' | 'v' | 'n' => 2,
        'i' | 'I' | 'l' | 'L' | 'V' | 'N' | 'f' => 4,
        'd' => 8,
        _ => return None,
    })
}

fn unsupported(kind: char) -> Error {
    Error::message(format!("pack / unpack の書式 {kind} には対応していません"))
}

/// 1 バイトに `bits` ビットずつの値を詰める。
fn put_digits(
    output: &mut Vec<u8>,
    text: &str,
    count: Option<usize>,
    bits: u32,
    high_first: bool,
) -> Result<()> {
    let digits: Vec<char> = text.chars().take(count.unwrap_or(usize::MAX)).collect();
    let per_byte = (8 / bits) as usize;
    for group in digits.chunks(per_byte) {
        let mut byte = 0;
        for (index, digit) in group.iter().enumerate() {
            let value = digit
                .to_digit(1 << bits)
                .ok_or_else(|| Error::message(format!("pack できない文字です: {digit}")))?;
            let place = if high_first { per_byte - 1 - index } else { index };
            byte |= (value as u8) << (place as u32 * bits);
        }
        output.push(byte);
    }
    Ok(())
}

fn take_digits(bytes: &[u8], count: usize, bits: u32, high_first: bool) -> String {
    let per_byte = (8 / bits) as usize;
    let digit = |index: usize| {
        let place = if high_first {
            per_byte - 1 - index % per_byte
        } else {
            index % per_byte
        };
        let value = bytes[index / per_byte] >> (place as u32 * bits) & ((1 << bits) - 1);
        char::from_digit(value.into(), 1 << bits)
            .unwrap_or('0')
            .to_ascii_uppercase()
    };
    (0..count.min(bytes.len() * per_byte)).map(digit).collect()
}

fn encode_base64(bytes: &[u8]) -> String {
    let mut output = String::new();
    for chunk in bytes.chunks(3) {
        let word = (0..3).fold(0u32, |word, index| {
            word << 8 | u32::from(*chunk.get(index).unwrap_or(&0))
        });
        for index in 0..4 {
            let letter = BASE64[(word >> (18 - index * 6) & 0x3f) as usize].into();
            output.push(if index <= chunk.len() { letter } else { '=' });
        }
    }
    output
}

fn decode_base64(text: &str) -> Vec<u8> {
    let values = text.bytes().take_while(|byte| *byte != b'=');
    let values: Vec<u32> = values
        .map(|byte| BASE64.iter().position(|letter| *letter == byte).unwrap_or(0) as u32)
        .collect();
    let decode = |chunk: &[u32]| {
        let word = (0..4).fold(0, |word, index| word << 6 | chunk.get(index).unwrap_or(&0));
        word.to_be_bytes()[1..chunk.len()].to_vec()
    };
    values.chunks(4).flat_map(decode).collect()
}

fn number_bytes(kind: char, value: &Value) -> Result<Vec<u8>> {
    let size = number_size(kind).unwrap_or(0);
    Ok(match kind {
        'd' => value.real()?.to_le_bytes().to_vec(),
        'f' => (value.real()? as f32).to_le_bytes().to_vec(),
        'n' | 'N' => value.int()?.to_be_bytes()[8 - size..].to_vec(),
        _ => value.int()?.to_le_bytes()[..size].to_vec(),
    })
}

fn number_value(kind: char, bytes: &[u8]) -> Value {
    let mut wide = [0; 8];
    wide[..bytes.len()].copy_from_slice(bytes);
    if matches!(kind, 'n' | 'N') {
        wide[..number_size(kind).unwrap_or(0)].reverse();
    }
    let word = u64::from_le_bytes(wide);
    match kind {
        'd' => Value::Real(f64::from_bits(word)),
        'f' => Value::Real(f32::from_bits(word as u32).into()),
        'c' => Value::Integer((word as i8).into()),
        's' => Value::Integer((word as i16).into()),
        'i' | 'l' => Value::Integer((word as i32).into()),
        _ => Value::Integer(word as i64),
    }
}

/// 値がなくなると終わる。空なら `null`。
pub fn pack(items: &[Value], template: &str) -> Result<Value> {
    let mut output = Vec::new();
    let mut items = items.iter();
    for Field { kind, count } in parse(template)? {
        if number_size(kind).is_some() {
            for item in items.by_ref().take(count.unwrap_or(usize::MAX)) {
                output.extend(number_bytes(kind, item)?);
            }
            continue;
        }
        match kind {
            'x' => output.resize(output.len() + count.unwrap_or(0), 0),
            'X' => output.truncate(output.len().saturating_sub(count.unwrap_or(0))),
            '@' => output.resize(output.len().max(count.unwrap_or(0)), 0),
            'p' | 'P' | 'u' | 'w' => return Err(unsupported(kind)),
            // `*` は、残りの値すべてに同じ書式を使う。
            _ => {
                for item in items.by_ref() {
                    let text = item.string()?.to_string();
                    match kind {
                        'a' | 'A' => {
                            let length = count.unwrap_or(text.chars().count());
                            let blank = if kind == 'a' { '\0' } else { ' ' };
                            output.extend(
                                text.chars()
                                    .chain(std::iter::repeat(blank))
                                    .take(length)
                                    .map(|letter| letter as u8),
                            );
                        }
                        'b' | 'B' => put_digits(&mut output, &text, count, 1, kind == 'B')?,
                        'h' | 'H' => put_digits(&mut output, &text, count, 4, kind == 'H')?,
                        _ => output.extend(decode_base64(&text)),
                    }
                    if count.is_some() {
                        break;
                    }
                }
            }
        }
        if items.len() == 0 {
            break;
        }
    }
    Ok(if output.is_empty() {
        Value::NULL
    } else {
        Value::Octet(output.into())
    })
}

pub fn unpack(bytes: &[u8], template: &str) -> Result<Value> {
    let mut values: Vec<Value> = Vec::new();
    let mut at = 0;
    for Field { kind, count } in parse(template)? {
        let rest = &bytes[at.min(bytes.len())..];
        if rest.is_empty() {
            break;
        }
        if let Some(size) = number_size(kind) {
            let length = count
                .unwrap_or(rest.len().div_ceil(size))
                .saturating_mul(size)
                .min(rest.len());
            values.extend(rest[..length].chunks(size).map(|bytes| number_value(kind, bytes)));
            at += length;
            continue;
        }
        match kind {
            'a' | 'A' => {
                let length = count.unwrap_or(rest.len()).min(rest.len());
                let units: Vec<u16> = rest[..length]
                    .iter()
                    .filter(|byte| **byte != 0)
                    .map(|byte| u16::from(*byte))
                    .collect();
                values.push(Str::from_units(units).into());
                at += length;
            }
            'b' | 'B' | 'h' | 'H' => {
                let (bits, per_byte) = if matches!(kind, 'b' | 'B') { (1, 8) } else { (4, 2) };
                let length = count.unwrap_or(usize::MAX).min(rest.len() * per_byte);
                values.push(take_digits(rest, length, bits, kind.is_ascii_uppercase()).into());
                at += length.div_ceil(per_byte);
            }
            'x' => at += count.unwrap_or(rest.len()),
            'X' => at = at.saturating_sub(count.unwrap_or(at)),
            '@' => at = count.unwrap_or(bytes.len()),
            'm' => {
                values.push(encode_base64(rest).into());
                at = bytes.len();
            }
            _ => return Err(unsupported(kind)),
        }
    }
    Ok(Object::array(values).into())
}
