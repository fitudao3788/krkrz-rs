//! `sprintf` 形式の書式。

use crate::{Error, Result, Str, Value, number};

struct Spec {
    minus: bool,
    plus: bool,
    space: bool,
    alternate: bool,
    zero: bool,
    width: usize,
    precision: Option<usize>,
}

/// C の `sprintf` と同じ書式。
pub fn format_string(format: &Str, args: &[Value]) -> Result<Str> {
    let source = format.units();
    let mut output = Vec::with_capacity(source.len());
    let mut args = args.iter();
    let mut next = || args.next().ok_or_else(|| Error::message("引数の数が不正です"));
    let mut at = 0;
    let broken = || Error::message("書式文字列が不正です");
    let peek = |at: usize| {
        source
            .get(at)
            .map_or('\0', |&unit| char::from_u32(unit.into()).unwrap_or('\0'))
    };
    while at < source.len() {
        if peek(at) != '%' {
            output.push(source[at]);
            at += 1;
            continue;
        }
        at += 1;
        let mut spec = Spec {
            minus: false,
            plus: false,
            space: false,
            alternate: false,
            zero: false,
            width: 0,
            precision: None,
        };
        loop {
            match peek(at) {
                '-' => spec.minus = true,
                '+' => spec.plus = true,
                ' ' => spec.space = true,
                '#' => spec.alternate = true,
                '0' => spec.zero = true,
                _ => break,
            }
            at += 1;
        }
        let mut number = |at: &mut usize| -> Result<Option<usize>> {
            if peek(*at) == '*' {
                *at += 1;
                return Ok(Some(next()?.int()?.unsigned_abs() as usize));
            }
            let start = *at;
            let mut value = 0;
            while let Some(digit) = peek(*at).to_digit(10) {
                value = value * 10 + digit as usize;
                *at += 1;
            }
            Ok((*at > start).then_some(value))
        };
        spec.width = number(&mut at)?.unwrap_or(0);
        if peek(at) == '.' {
            at += 1;
            spec.precision = Some(number(&mut at)?.unwrap_or(0));
        }
        if spec.width > 1000 || spec.precision.is_some_and(|precision| precision > 1000) {
            return Err(broken());
        }
        let kind = peek(at);
        at += 1;
        match kind {
            '%' => output.push(u16::from(b'%')),
            'c' | 's' => {
                let text = next()?.string()?;
                let mut length = spec
                    .precision
                    .filter(|&length| length > 0)
                    .unwrap_or(text.len())
                    .min(text.len());
                if kind == 'c' {
                    length = length.min(1);
                }
                let padding = std::iter::repeat_n(u16::from(b' '), spec.width.saturating_sub(length));
                if spec.minus {
                    output.extend(&text.units()[..length]);
                    output.extend(padding);
                } else {
                    output.extend(padding);
                    output.extend(&text.units()[..length]);
                }
            }
            'd' | 'i' | 'u' | 'o' | 'x' | 'X' => {
                let value = next()?.int()?;
                output.extend(integer(&spec, kind, value).encode_utf16());
            }
            'f' | 'e' | 'E' | 'g' | 'G' | 'a' | 'A' => {
                let value = next()?.real()?;
                output.extend(real(&spec, kind, value).encode_utf16());
            }
            _ => return Err(broken()),
        }
    }
    Ok(Str::from_units(output))
}

fn pad(spec: &Spec, sign: &str, digits: &str, allows_zero: bool) -> String {
    let length = sign.len() + digits.len();
    let missing = spec.width.saturating_sub(length);
    if spec.minus {
        format!("{sign}{digits}{}", " ".repeat(missing))
    } else if spec.zero && allows_zero {
        format!("{sign}{}{digits}", "0".repeat(missing))
    } else {
        format!("{}{sign}{digits}", " ".repeat(missing))
    }
}

fn sign(spec: &Spec, is_negative: bool) -> &'static str {
    match (is_negative, spec.plus, spec.space) {
        (true, ..) => "-",
        (_, true, _) => "+",
        (_, _, true) => " ",
        _ => "",
    }
}

fn integer(spec: &Spec, kind: char, value: i64) -> String {
    let (sign, digits) = match kind {
        'd' | 'i' => (sign(spec, value < 0), value.unsigned_abs().to_string()),
        'u' => ("", (value as u64).to_string()),
        'o' => (if spec.alternate { "0" } else { "" }, format!("{value:o}")),
        'x' => (
            if spec.alternate && value != 0 { "0x" } else { "" },
            format!("{value:x}"),
        ),
        _ => (
            if spec.alternate && value != 0 { "0X" } else { "" },
            format!("{value:X}"),
        ),
    };
    let precision = spec.precision.unwrap_or(0);
    let digits = format!("{}{digits}", "0".repeat(precision.saturating_sub(digits.len())));
    pad(spec, sign, &digits, spec.precision.is_none())
}

fn real(spec: &Spec, kind: char, value: f64) -> String {
    let sign = sign(spec, value.is_sign_negative() && !value.is_nan());
    let magnitude = value.abs();
    if !value.is_finite() {
        return pad(spec, sign, if value.is_nan() { "nan" } else { "inf" }, false);
    }
    let precision = spec.precision.unwrap_or(6);
    let digits = match kind {
        'f' => format!("{magnitude:.precision$}"),
        'e' | 'E' => {
            let text = format!("{magnitude:.precision$e}");
            let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
            let exponent: i32 = exponent.parse().unwrap_or(0);
            format!(
                "{mantissa}e{}{:02}",
                if exponent < 0 { '-' } else { '+' },
                exponent.abs()
            )
        }
        _ if magnitude == 0.0 => "0".into(),
        _ => number::general(magnitude, precision, spec.alternate),
    };
    let digits = if kind.is_ascii_uppercase() {
        digits.to_uppercase()
    } else {
        digits
    };
    pad(spec, sign, &digits, true)
}
