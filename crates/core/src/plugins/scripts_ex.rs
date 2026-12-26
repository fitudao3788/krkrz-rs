//! `scriptsEx.dll`。オブジェクトの中身を調べる関数を `Scripts` に足す。

use krkrz_tjs2::{Call, ClassBuilder, Object, Result, Value, flag};
use md5::{Digest, Md5};

pub fn md5_text(bytes: &[u8]) -> String {
    Md5::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn equals(left: &Value, right: &Value, is_loose: bool) -> bool {
    if let (Some(a), Some(b)) = (left.as_object(), right.as_object()) {
        if a == b {
            return true;
        }
        if let (Some(a), Some(b)) = (a.items(), b.items()) {
            let (a, b) = (a.borrow().clone(), b.borrow().clone());
            return a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| equals(a, b, is_loose));
        }
        if a.is_dictionary() && b.is_dictionary() {
            return a.member_count() == b.member_count()
                && a.members().iter().all(|(name, value)| match b.slot(name) {
                    Some(other) => equals(value, &other, is_loose),
                    None => is_loose,
                });
        }
    }
    let is_number = |value: &Value| matches!(value, Value::Integer(_) | Value::Real(_));
    if is_loose && is_number(left) && is_number(right) {
        left.equals(right)
    } else {
        left.identical(right)
    }
}

fn foreach(call: &Call) -> Result<Value> {
    call.require(2)?;
    let object = call.arg(0).object()?;
    let visit = |key: Value, value: Value| {
        let args: Vec<Value> = [key, value]
            .into_iter()
            .chain(call.args[2..].iter().cloned())
            .collect();
        krkrz_tjs2::call_value(call.arg(1), call.this, &args)
    };
    if let Some(items) = object.items() {
        let count = items.borrow().len();
        for index in 0..count {
            let item = items.borrow().get(index).cloned().unwrap_or_default();
            let result = visit(index.into(), item)?;
            if !result.is_void() {
                return Ok(result);
            }
        }
    } else {
        for (name, value) in object.members() {
            let result = visit(name.into(), value)?;
            if !result.is_void() {
                return Ok(result);
            }
        }
    }
    Ok(Value::Void)
}

fn clone(value: &Value) -> Result<Value> {
    let Some(object) = value.as_object() else {
        return Ok(value.clone());
    };
    if let Some(items) = object.items() {
        let items = items.borrow().clone();
        return Ok(Object::array(items.iter().map(clone).collect::<Result<_>>()?).into());
    }
    if object.is_dictionary() {
        let copy = Object::dictionary();
        for (name, value) in object.members() {
            copy.put(name, clone(&value)?, flag::IGNORE_PROPERTY);
        }
        return Ok(copy.into());
    }
    match object.get_member(&"clone".into(), flag::MUST_EXIST, object) {
        Ok(function) => krkrz_tjs2::call_value(&function, Some(object), &[]),
        Err(_) => Ok(value.clone()),
    }
}

/// プロパティを読み書きするときの対象と `this`。
fn target(value: &Value) -> Result<(&Object, &Object)> {
    let object = value.object()?;
    let this = match value {
        Value::Object(_, Some(this)) => this,
        _ => object,
    };
    Ok((object, this))
}

fn get_property(call: &Call) -> Result<Value> {
    call.require(2)?;
    let (object, this) = target(call.arg(0))?;
    let flags = call.get_or(2, flag::MUST_EXIST)?;
    match call.arg(1) {
        Value::Integer(index) => object.get_index(*index, flags, this),
        name => object.get_member(&name.string()?, flags, this),
    }
}

fn set_property(call: &Call) -> Result<Value> {
    call.require(3)?;
    let (object, this) = target(call.arg(0))?;
    let flags = call.get_or(3, flag::ENSURE)?;
    let value = call.arg(2).clone();
    match call.arg(1) {
        Value::Integer(index) => object.set_index(*index, value, flags, this)?,
        name => object.set_member(&name.string()?, value, flags, this)?,
    }
    Ok(Value::Void)
}

pub fn register(global: &Object) {
    ClassBuilder::extend(global, "Scripts")
        .static_method("getObjectKeys", |call| {
            let mut names: Vec<_> = call
                .arg(0)
                .object()?
                .members()
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            names.sort_by(|a, b| a.units().cmp(b.units()));
            Ok(Object::array(names.into_iter().map(Value::from).collect()).into())
        })
        .static_method("getObjectCount", |call| {
            Ok(call.arg(0).object()?.member_count().into())
        })
        .static_method("getObjectContext", |call| match call.arg(0) {
            Value::Object(_, context) => Ok(context.clone().into()),
            other => other.object().map(|_| Value::Void),
        })
        .static_method("isNullContext", |call| {
            Ok(matches!(call.arg(0), Value::Object(_, None)).into())
        })
        .static_method("equalStruct", |call| {
            Ok(equals(call.arg(0), call.arg(1), false).into())
        })
        .static_method("equalStructNumericLoose", |call| {
            Ok(equals(call.arg(0), call.arg(1), true).into())
        })
        .static_method("foreach", foreach)
        .static_method("clone", |call| clone(call.arg(0)))
        .static_method("getMD5HashString", |call| match call.arg(0) {
            Value::Octet(bytes) => Ok(md5_text(bytes).into()),
            other => Err(krkrz_tjs2::Error::message(format!(
                "{} はオクテット列ではありません",
                other.type_name()
            ))),
        })
        .static_method("rehash", |_| Ok(Value::Void))
        .static_method("propGet", get_property)
        .static_method("propSet", set_property)
        .static_method("safeEvalStorage", |call| {
            krkrz_tjs2::load_structure(&call.get::<String>(0)?, &call.get::<String>(1)?)
        })
        .constant("pfMemberEnsure", flag::ENSURE)
        .constant("pfMemberMustExist", flag::MUST_EXIST)
        .constant("pfIgnoreProp", flag::IGNORE_PROPERTY)
        .constant("pfHiddenMember", flag::HIDDEN)
        .constant("pfStaticMember", flag::STATIC);
}
