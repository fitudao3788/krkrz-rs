//! 数値と文字列の変換。

use crate::Value;

pub fn is_space(unit: u16) -> bool {
    matches!(unit, 0x09..=0x0d | 0x20)
}

fn digit(unit: u16) -> Option<u32> {
    char::from_u32(u32::from(unit))?.to_digit(16)
}

/// 文字列全体を数値として読む。後ろの余分な文字は無視し、数値でなければ 0 にする。
pub fn parse(units: &[u16]) -> Value {
    let mut at = units.iter().take_while(|&&unit| is_space(unit)).count();
    let mut negative = false;
    if let Some(&sign) = units.get(at)
        && (sign == b'-' as u16 || sign == b'+' as u16)
    {
        negative = sign == b'-' as u16;
        at += 1;
        at += units[at..].iter().take_while(|&&unit| is_space(unit)).count();
    }
    match parse_prefix(&units[at..]) {
        Some((Value::Integer(value), _)) if negative => Value::Integer(value.wrapping_neg()),
        Some((Value::Real(value), _)) if negative => Value::Real(-value),
        Some((value, _)) => value,
        None => Value::Integer(0),
    }
}

/// 先頭にある符号なしの数値と、その長さを返す。
pub fn parse_prefix(units: &[u16]) -> Option<(Value, usize)> {
    for (word, value) in [
        ("true", Value::Integer(1)),
        ("false", Value::Integer(0)),
        ("NaN", Value::Real(f64::NAN)),
        ("Infinity", Value::Real(f64::INFINITY)),
    ] {
        let length = word.len();
        if units.len() >= length && word.encode_utf16().eq(units[..length].iter().copied()) {
            return Some((value, length));
        }
    }
    let first = *units.first()?;
    if first == b'0' as u16 {
        let marker = units
            .get(1)
            .and_then(|&unit| u8::try_from(unit).ok())
            .unwrap_or(0);
        match marker {
            b'x' | b'X' => return Some(parse_radix(units, 2, 4)),
            b'b' | b'B' => return Some(parse_radix(units, 2, 1)),
            b'0'..=b'7'
                if !units
                    .iter()
                    .take_while(|&&unit| digit(unit).is_some_and(|value| value < 10) || unit == b'.' as u16)
                    .any(|&unit| unit == b'.' as u16) =>
            {
                return Some(parse_radix(units, 1, 3));
            }
            _ => {}
        }
    }
    parse_decimal(units)
}

fn parse_radix(units: &[u16], start: usize, bits: u32) -> (Value, usize) {
    let mut at = start;
    let (mut integer, mut fraction, mut scale) = (0u64, 0f64, 1f64);
    let radix = 1u32 << bits;
    let next = |at: usize| {
        units
            .get(at)
            .and_then(|&unit| digit(unit))
            .filter(|&value| value < radix)
    };
    let mut real = 0f64;
    while let Some(value) = next(at) {
        integer = integer << bits | u64::from(value);
        real = real * f64::from(radix) + f64::from(value);
        at += 1;
    }
    let mut is_real = false;
    if units.get(at) == Some(&(b'.' as u16)) && next(at + 1).is_some() {
        is_real = true;
        at += 1;
        while let Some(value) = next(at) {
            scale /= f64::from(radix);
            fraction += f64::from(value) * scale;
            at += 1;
        }
    }
    if matches!(units.get(at), Some(&unit) if unit == b'p' as u16 || unit == b'P' as u16) {
        let sign = units.get(at + 1).copied();
        let signed = sign == Some(b'-' as u16) || sign == Some(b'+' as u16);
        let mut end = at + 1 + usize::from(signed);
        let mut exponent = 0i32;
        while let Some(value) = units
            .get(end)
            .and_then(|&unit| digit(unit))
            .filter(|&value| value < 10)
        {
            exponent = exponent.saturating_mul(10).saturating_add(value as i32);
            end += 1;
        }
        let exponent = if sign == Some(b'-' as u16) {
            -exponent
        } else {
            exponent
        };
        return (Value::Real((real + fraction) * 2f64.powi(exponent)), end);
    }
    (
        if is_real {
            Value::Real(real + fraction)
        } else {
            Value::Integer(integer as i64)
        },
        at,
    )
}

fn parse_decimal(units: &[u16]) -> Option<(Value, usize)> {
    let is_digit = |at: usize| {
        units
            .get(at)
            .is_some_and(|&unit| (b'0' as u16..=b'9' as u16).contains(&unit))
    };
    let digits_from = |mut at: usize| {
        while is_digit(at) {
            at += 1;
        }
        at
    };
    let mut end = digits_from(0);
    let has_integer = end > 0;
    let mut is_real = false;
    if units.get(end) == Some(&(b'.' as u16)) && (has_integer || is_digit(end + 1)) {
        is_real = true;
        end = digits_from(end + 1);
    }
    if end == 0 {
        return None;
    }
    let mut text: String = units[..end].iter().map(|&unit| unit as u8 as char).collect();
    if matches!(units.get(end), Some(&unit) if unit == b'e' as u16 || unit == b'E' as u16) {
        let signed = matches!(units.get(end + 1), Some(&unit) if unit == b'-' as u16 || unit == b'+' as u16);
        let start = end + 1 + usize::from(signed);
        if is_digit(start) {
            let stop = digits_from(start);
            text.extend(units[end..stop].iter().map(|&unit| unit as u8 as char));
            end = stop;
            is_real = true;
        }
    }
    let value = if is_real {
        Value::Real(text.parse().unwrap_or(0.0))
    } else {
        Value::Integer(text.bytes().fold(0i64, |value, byte| {
            value.wrapping_mul(10).wrapping_add(i64::from(byte - b'0'))
        }))
    };
    Some((value, end))
}

/// C の `%.15g` と同じ書式。
pub fn real_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "+Infinity" } else { "-Infinity" }.into();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0.0" } else { "+0.0" }.into();
    }
    general(value, 15, false)
}

/// C の `%g`。`keep_zeros` は `#` の指定。
pub fn general(value: f64, precision: usize, keep_zeros: bool) -> String {
    let precision = precision.max(1);
    let scientific = format!("{value:.*e}", precision - 1);
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trim = |text: String| {
        if keep_zeros || !text.contains('.') {
            text
        } else {
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        }
    };
    if exponent < -4 || exponent >= precision as i32 {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", trim(mantissa.to_string()), exponent.abs())
    } else {
        trim(format!(
            "{value:.*}",
            (precision as i32 - 1 - exponent).max(0) as usize
        ))
    }
}
