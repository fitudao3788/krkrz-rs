//! `Array` クラス。

use std::{cell::RefCell, cmp::Ordering};

use super::regexp::RegExp;
use crate::{
    Call, ClassBuilder, Error, Object, Result, Str, Value, object::call_value, pack, runtime, structure,
};

pub fn register(global: &Object) -> Object {
    ClassBuilder::new("Array", |_| {})
        .constructor(|_| Ok(Value::Void))
        // 配列からは直接読まれる。クラスからプロパティを取り出すもののために備える。
        .property(
            "count",
            |call| Ok(items(call)?.borrow().len().into()),
            |call| {
                let name = Str::from("count");
                let array = call.this()?;
                array.set_member(&name, call.arg(0).clone(), 0, array)?;
                Ok(Value::Void)
            },
        )
        .method("load", load)
        .method("save", save)
        .method("saveStruct", save_struct)
        .method("pack", |call| {
            call.require(1)?;
            let values = items(call)?.borrow().clone();
            pack::pack(&values, &call.arg(0).string()?.to_string())
        })
        .static_method("loadStruct", |call| {
            runtime::load_structure(
                &call.arg(0).string()?.to_string(),
                &call.arg(1).string()?.to_string(),
            )
        })
        .method("split", |call| {
            call.require(2)?;
            let parts = split(call.arg(0), &call.arg(1).string()?, call.arg(3).truthy())?;
            replace(call, parts)
        })
        .method("join", join)
        .method("sort", sort)
        .method("reverse", |call| {
            items(call)?.borrow_mut().reverse();
            Ok(Value::Void)
        })
        .method("assign", |call| {
            call.require(1)?;
            let source = source_of(call.arg(0))?;
            let values = match source.items() {
                Some(items) => items.borrow().clone(),
                None => source
                    .members()
                    .into_iter()
                    .flat_map(|(name, value)| [name.into(), value])
                    .collect(),
            };
            replace(call, values)
        })
        .method("assignStruct", |call| {
            call.require(1)?;
            structure::assign_structure(call.this()?, call.arg(0))?;
            Ok(Value::Void)
        })
        .method("clear", |call| replace(call, Vec::new()))
        .method("erase", |call| {
            call.require(1)?;
            let items = items(call)?;
            let index = existing_index(call.arg(0).int()?, items.borrow().len())?;
            let removed = items.borrow_mut().remove(index);
            drop(removed);
            Ok(Value::Void)
        })
        .method("remove", remove)
        .method("insert", |call| {
            call.require(2)?;
            let items = items(call)?;
            let length = items.borrow().len() as i64;
            let index = call.arg(0).int()?;
            let index = if index < 0 { index + length } else { index };
            if !(0..=length).contains(&index) {
                return Err(Error::message("値が範囲外です"));
            }
            items.borrow_mut().insert(index as usize, call.arg(1).clone());
            Ok(Value::Void)
        })
        .method("add", |call| {
            call.require(1)?;
            let mut items = items(call)?.borrow_mut();
            items.push(call.arg(0).clone());
            Ok((items.len() - 1).into())
        })
        .method("push", |call| {
            let mut items = items(call)?.borrow_mut();
            items.extend_from_slice(call.args);
            Ok(items.len().into())
        })
        .method("pop", |call| {
            Ok(items(call)?.borrow_mut().pop().unwrap_or_default())
        })
        .method("shift", |call| {
            let mut items = items(call)?.borrow_mut();
            Ok(if items.is_empty() {
                Value::Void
            } else {
                items.remove(0)
            })
        })
        .method("unshift", |call| {
            let mut items = items(call)?.borrow_mut();
            items.splice(0..0, call.args.iter().cloned());
            Ok(items.len().into())
        })
        .method("find", |call| {
            call.require(1)?;
            let items = items(call)?.borrow();
            let start = call.given(1).map_or(Ok(0), Value::int)?;
            let start = if start < 0 {
                start + items.len() as i64
            } else {
                start
            }
            .max(0) as usize;
            let found = items
                .iter()
                .skip(start)
                .position(|item| call.arg(0).identical(item));
            Ok(found.map_or(Value::Integer(-1), |index| (index + start).into()))
        })
        .register(global)
}

fn items<'a>(call: &Call<'a>) -> Result<&'a RefCell<Vec<Value>>> {
    call.this()?
        .items()
        .ok_or_else(|| Error::message("Array のインスタンスではありません"))
}

/// 値の `this`、なければ本体。
fn source_of(value: &Value) -> Result<&Object> {
    match value {
        Value::Object(_, Some(this)) => Ok(this),
        _ => value.object(),
    }
}

fn replace(call: &Call, values: Vec<Value>) -> Result<Value> {
    let previous = items(call)?.replace(values);
    drop(previous);
    Ok(call.this()?.clone().into())
}

fn existing_index(index: i64, length: usize) -> Result<usize> {
    let index = if index < 0 { index + length as i64 } else { index };
    usize::try_from(index)
        .ok()
        .filter(|&index| index < length)
        .ok_or_else(|| Error::message("値が範囲外です"))
}

pub fn split(pattern: &Value, text: &Str, purges_empty: bool) -> Result<Vec<Value>> {
    if let Some(expression) = pattern.as_object().and_then(Object::native::<RegExp>) {
        return expression.split(text, purges_empty);
    }
    let delimiters = pattern.string()?;
    let parts = text.units().split(|unit| delimiters.units().contains(unit));
    Ok(parts
        .filter(|part| !purges_empty || !part.is_empty())
        .map(|part| Str::from_units(part).into())
        .collect())
}

fn join(call: &Call) -> Result<Value> {
    call.require(1)?;
    let delimiter = call.arg(0).string()?;
    let purges_empty = call.arg(2).truthy();
    let mut output = Vec::new();
    let mut is_first = true;
    for item in items(call)?.borrow().iter() {
        if purges_empty && item.is_void() {
            continue;
        }
        if !std::mem::take(&mut is_first) {
            output.extend(delimiter.units());
        }
        output.extend(item.string()?.units());
    }
    Ok(Str::from_units(output).into())
}

fn numeric(left: &Value, right: &Value) -> Result<Ordering> {
    let both_strings = matches!((left, right), (Value::String(_), Value::String(_)));
    let order = if both_strings {
        left.number()?.compare(&right.number()?)?
    } else {
        left.compare(right)?
    };
    Ok(order.unwrap_or(Ordering::Equal))
}

fn textual(left: &Value, right: &Value) -> Result<Ordering> {
    Ok(left.string()?.cmp(&right.string()?))
}

fn sort(call: &Call) -> Result<Value> {
    let items = items(call)?;
    let mut values = std::mem::take(&mut *items.borrow_mut());
    let mut failure = None;
    let mut sort_with = |compare: &dyn Fn(&Value, &Value) -> Result<Ordering>| {
        merge_sort(&mut values, &mut |left, right| {
            compare(left, right).unwrap_or_else(|error| {
                failure.get_or_insert(error);
                Ordering::Equal
            })
        });
    };
    match call.arg(0) {
        function @ Value::Object(Some(_), _) => sort_with(&|left, right| {
            let precedes = |left: &Value, right: &Value| {
                call_value(function, None, &[left.clone(), right.clone()]).map(|result| result.truthy())
            };
            Ok(if precedes(right, left)? {
                Ordering::Greater
            } else {
                Ordering::Less
            })
        }),
        method => match method
            .string()?
            .units()
            .first()
            .map_or('+', |&unit| unit as u8 as char)
        {
            '-' => sort_with(&|left, right| Ok(right.compare(left)?.unwrap_or(Ordering::Equal))),
            '0' => sort_with(&numeric),
            '9' => sort_with(&|left, right| numeric(right, left)),
            'a' => sort_with(&textual),
            'z' => sort_with(&|left, right| textual(right, left)),
            _ => sort_with(&|left, right| Ok(left.compare(right)?.unwrap_or(Ordering::Equal))),
        },
    }
    // 比較関数が配列に触れていても、並べ替えた結果で置き換える。
    let previous = items.replace(values);
    drop(previous);
    failure.map_or(Ok(Value::Void), |error| Err(error.with_member(String::new)))
}

/// 比較関数が矛盾した答えを返しても止まらない、安定な並べ替え。
fn merge_sort(values: &mut Vec<Value>, compare: &mut dyn FnMut(&Value, &Value) -> Ordering) {
    let length = values.len();
    let mut width = 1;
    while width < length {
        let mut merged = Vec::with_capacity(length);
        for chunk in values.chunks(width * 2) {
            let (mut left, mut right) = chunk.split_at(width.min(chunk.len()));
            while let ([first_left, rest_left @ ..], [first_right, rest_right @ ..]) = (left, right) {
                if compare(first_left, first_right).is_gt() {
                    merged.push(first_right.clone());
                    right = rest_right;
                } else {
                    merged.push(first_left.clone());
                    left = rest_left;
                }
            }
            merged.extend_from_slice(left);
            merged.extend_from_slice(right);
        }
        *values = merged;
        width *= 2;
    }
}

fn remove(call: &Call) -> Result<Value> {
    call.require(1)?;
    let removes_all = call.args.get(1).is_none_or(Value::truthy);
    let mut removed = Vec::new();
    let mut items = items(call)?.borrow_mut();
    let mut index = 0;
    while index < items.len() {
        if call.arg(0).identical(&items[index]) {
            removed.push(items.remove(index));
            if !removes_all {
                break;
            }
        } else {
            index += 1;
        }
    }
    drop(items);
    Ok(removed.len().into())
}

fn load(call: &Call) -> Result<Value> {
    call.require(1)?;
    let text = runtime::host()?.read_text(
        &call.arg(0).string()?.to_string(),
        &call.arg(1).string()?.to_string(),
    )?;
    let mut lines: Vec<Value> = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while at < text.len() {
        if text[at] == 0x0d || text[at] == 0x0a {
            lines.push(Str::from_units(&text[start..at]).into());
            at += if text[at] == 0x0d && text.get(at + 1) == Some(&0x0a) {
                2
            } else {
                1
            };
            start = at;
        } else {
            at += 1;
        }
    }
    if start < text.len() {
        lines.push(Str::from_units(&text[start..]).into());
    }
    replace(call, lines)
}

fn save(call: &Call) -> Result<Value> {
    call.require(1)?;
    let mut text = Vec::new();
    for item in items(call)?.borrow().iter() {
        if matches!(item, Value::String(_) | Value::Integer(_) | Value::Real(_)) {
            text.extend(item.string()?.units());
        }
        text.extend([0x0d, 0x0a]);
    }
    let (name, mode) = (
        call.arg(0).string()?.to_string(),
        call.arg(1).string()?.to_string(),
    );
    runtime::host()?.write_text(&name, &mode, &text)?;
    Ok(call.this()?.clone().into())
}

pub fn save_struct(call: &Call) -> Result<Value> {
    call.require(1)?;
    let value = call.this()?.clone().into();
    let (name, mode) = (
        call.arg(0).string()?.to_string(),
        call.arg(1).string()?.to_string(),
    );
    if mode.contains('b') {
        runtime::host()?.write_binary(&name, &mode, &structure::to_binary(&value))?;
    } else {
        runtime::host()?.write_text(&name, &mode, &structure::to_expression(&value, "\r\n")?)?;
    }
    Ok(call.this()?.clone().into())
}
