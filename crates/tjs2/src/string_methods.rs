//! 文字列とオクテット列のメンバー。

use std::rc::Rc;

use crate::{Error, Object, Result, Str, Value, classes, format::format_string, number, pack, structure};

pub fn string_member(text: &Str, name: &Str) -> Result<Value> {
    if name.eq_str("length") {
        return Ok(text.len().into());
    }
    if name
        .units()
        .first()
        .is_some_and(|unit| (0x30..=0x39).contains(unit))
    {
        return character(text, number::parse(name.units()).int()?);
    }
    Err(Error::MemberNotFound)
}

pub fn character(text: &Str, index: i64) -> Result<Value> {
    if index == text.len() as i64 {
        return Ok(Str::empty().into());
    }
    let unit = usize::try_from(index)
        .ok()
        .and_then(|index| text.units().get(index));
    unit.map(|&unit| Str::from_units(vec![unit]).into())
        .ok_or_else(|| Error::message("値が範囲外です"))
}

pub fn octet_member(octet: &Rc<[u8]>, name: &Str) -> Result<Value> {
    if name.eq_str("length") {
        return Ok(octet.len().into());
    }
    Err(Error::MemberNotFound)
}

pub fn octet_byte(octet: &Rc<[u8]>, index: i64) -> Result<Value> {
    let byte = usize::try_from(index).ok().and_then(|index| octet.get(index));
    byte.map(|&byte| byte.into())
        .ok_or_else(|| Error::message("値が範囲外です"))
}

pub fn call_octet(octet: &Rc<[u8]>, name: &Str, args: &[Value]) -> Result<Value> {
    if !name.eq_str("unpack") {
        return Err(Error::MemberNotFound);
    }
    let template = args.first().ok_or(Error::BadParameterCount)?;
    pack::unpack(octet, &template.string()?.to_string())
}

fn find(text: &[u16], pattern: &[u16], start: usize) -> Option<usize> {
    if pattern.is_empty() {
        return (start <= text.len()).then_some(start);
    }
    text.get(start..)?
        .windows(pattern.len())
        .position(|window| window == pattern)
        .map(|index| index + start)
}

pub fn call_string(text: &Str, name: &Str, args: &[Value]) -> Result<Value> {
    let units = text.units();
    let expect = |range: std::ops::RangeInclusive<usize>| {
        if range.contains(&args.len()) {
            Ok(())
        } else {
            Err(Error::BadParameterCount)
        }
    };
    let name = name.to_string();
    Ok(match name.as_str() {
        "charAt" => {
            expect(1..=1)?;
            let unit = usize::try_from(args[0].int()?)
                .ok()
                .and_then(|index| units.get(index));
            unit.map_or_else(Str::empty, |&unit| Str::from_units(vec![unit]))
                .into()
        }
        "indexOf" => {
            expect(1..=2)?;
            let pattern = args[0].string()?;
            let start = args.get(1).map_or(Ok(0), Value::int)?.max(0) as usize;
            if units.is_empty() || pattern.is_empty() || start >= units.len() {
                return Ok(Value::Integer(-1));
            }
            find(units, pattern.units(), start).map_or(Value::Integer(-1), Value::from)
        }
        "toUpperCase" | "toLowerCase" => {
            expect(0..=0)?;
            let is_upper = name == "toUpperCase";
            let convert = |&unit: &u16| match u8::try_from(unit) {
                Ok(byte) if is_upper => byte.to_ascii_uppercase().into(),
                Ok(byte) => byte.to_ascii_lowercase().into(),
                Err(_) => unit,
            };
            Str::from_units(units.iter().map(convert).collect::<Vec<_>>()).into()
        }
        "substring" | "substr" => {
            expect(1..=2)?;
            let Some(rest) = usize::try_from(args[0].int()?)
                .ok()
                .and_then(|start| units.get(start..))
            else {
                return Ok(Str::empty().into());
            };
            let count = args.get(1).map_or(Ok(rest.len() as i64), Value::int)?.max(0) as usize;
            Str::from_units(&rest[..count.min(rest.len())]).into()
        }
        "sprintf" => format_string(text, args)?.into(),
        "replace" => {
            if args.len() < 2 {
                return Err(Error::BadParameterCount);
            }
            args[0]
                .object()?
                .call("replace", &[text.clone().into(), args[1].clone()])?
        }
        "escape" => structure::escape(text).into(),
        "split" => {
            if args.is_empty() {
                return Err(Error::BadParameterCount);
            }
            let purges_empty = args.get(2).is_some_and(Value::truthy);
            Object::array(classes::array::split(&args[0], text, purges_empty)?).into()
        }
        "trim" => {
            expect(0..=0)?;
            let is_blank = |unit: &u16| (1..=0x20).contains(unit);
            let start = units.iter().take_while(|unit| is_blank(unit)).count();
            let end = units[start..]
                .iter()
                .rev()
                .take_while(|unit| is_blank(unit))
                .count();
            Str::from_units(&units[start..units.len() - end]).into()
        }
        "reverse" => {
            expect(0..=0)?;
            Str::from_units(units.iter().rev().copied().collect::<Vec<_>>()).into()
        }
        "repeat" => {
            expect(1..=1)?;
            Str::from_units(units.repeat(args[0].int()?.max(0) as usize)).into()
        }
        _ => return Err(Error::MemberNotFound),
    })
}
