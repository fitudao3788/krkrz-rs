//! 名前の付いた値を入れ子に並べた付加情報 (効果や塗りなど) と、辞書との変換。

use std::rc::Rc;

use krkrz_graphics::psd::{Descriptor, Item, Key, Layer};
use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use super::{
    PsdFile,
    convert::{dictionary, elements, int, key, list, member},
    layer, psd,
};

const EFFECTS: &[u8; 4] = b"lfx2";

const FILLS: [(&[u8; 4], &str); 3] = [(b"SoCo", "solid"), (b"GdFl", "gradient"), (b"PtFl", "pattern")];

fn unit_name(unit: &[u8; 4]) -> &'static str {
    match unit {
        b"#Pnt" => "points",
        b"#Mlm" => "millimeters",
        b"#Ang" => "angle",
        b"#Rsl" => "density",
        b"#Rlt" => "distance",
        b"#Nne" => "none",
        b"#Prc" => "percent",
        b"#Pxl" => "pixels",
        _ => "unknown",
    }
}

pub fn fill_name(kind: &[u8; 4]) -> Option<&'static str> {
    FILLS.iter().find(|(key, _)| *key == kind).map(|(_, name)| *name)
}

/// 名前の付いた値の前にある、版の番号の長さ。
fn head_length(key: &[u8; 4]) -> usize {
    match key {
        b"SoCo" | b"GdFl" | b"PtFl" | b"vstk" | b"CgEd" => 4,
        EFFECTS | b"vscg" | b"vogk" => 8,
        b"SoLd" | b"SoLE" => 12,
        _ => 0,
    }
}

pub fn to_dictionary(descriptor: &Descriptor) -> Value {
    let info = Object::dictionary();
    for (name, item) in descriptor.items() {
        info.define(&name.to_string(), to_value(item));
    }
    info.into()
}

fn to_value(item: &Item) -> Value {
    match item {
        Item::Integer(number) => int(*number),
        Item::Large(number) => int(*number),
        Item::Real(number) => (*number).into(),
        Item::Measure(unit, value) => {
            dictionary([("value", (*value).into()), ("unit", unit_name(unit).into())]).into()
        }
        Item::Bool(flag) => int(*flag),
        Item::Text(units) => {
            let text = String::from_utf16_lossy(units);
            text.trim_end_matches('\0').into()
        }
        Item::Choice(kind, value) => dictionary([
            ("type", kind.to_string().into()),
            ("value", value.to_string().into()),
        ])
        .into(),
        Item::List(items) => list(items.iter().map(to_value)),
        Item::Descriptor(_, descriptor) => to_dictionary(descriptor),
        Item::Class(_, _, class) => class.to_string().into(),
        Item::Raw(bytes) => Value::Octet(bytes[..].into()),
        Item::Alias(bytes) => String::from_utf8_lossy(bytes).as_ref().into(),
        Item::Measures(..) | Item::Table(..) | Item::Reference(_) => Value::Void,
    }
}

/// `changes` にもある項目だけを書き換える。
fn merge(descriptor: &mut Descriptor, changes: &Value) -> Result<()> {
    for (name, item) in descriptor.items_mut() {
        if let Some(value) = member(changes, &name.to_string())? {
            merge_item(item, &value)?;
        }
    }
    Ok(())
}

fn merge_item(item: &mut Item, change: &Value) -> Result<()> {
    let is_object = change.as_object().is_some();
    match item {
        Item::Integer(number) => *number = change.int()? as i32,
        Item::Large(number) => *number = change.int()?,
        Item::Real(number) => *number = change.real()?,
        Item::Bool(flag) => *flag = change.int()? != 0,
        // 終わりの印があったものは、付けたままにする。
        Item::Text(units) => {
            let end = units.last().copied().filter(|unit| *unit == 0);
            *units = change.string()?.to_string().encode_utf16().chain(end).collect();
        }
        Item::Measure(_, number) if is_object => {
            if let Some(value) = member(change, "value")? {
                *number = value.real()?;
            }
        }
        Item::Measure(_, number) => *number = change.real()?,
        Item::Choice(kind, chosen) if is_object => {
            for (key, name) in [(kind, "type"), (chosen, "value")] {
                if let Some(value) = member(change, name)? {
                    rename(key, &value)?;
                }
            }
        }
        Item::Choice(_, chosen) => rename(chosen, change)?,
        Item::List(items) => {
            for (item, value) in items.iter_mut().zip(elements(change).unwrap_or_default()) {
                if !value.is_void() {
                    merge_item(item, &value)?;
                }
            }
        }
        Item::Descriptor(_, descriptor) => merge(descriptor, change)?,
        _ => {}
    }
    Ok(())
}

fn rename(key: &mut Key, name: &Value) -> Result<()> {
    let name = name.string()?.to_string();
    if !key.is(&name) {
        *key = Key::new(&name);
    }
    Ok(())
}

fn described(layer: &Layer, key: &[u8; 4], head: usize) -> Value {
    let descriptor = layer.descriptor(key, head);
    descriptor.map_or(Value::Void, |descriptor| to_dictionary(&descriptor))
}

/// 負の数を指定すると、名前から決める。
fn head_argument(call: &Call, index: usize, key: &[u8; 4]) -> Result<usize> {
    let head: i64 = call.get_or(index, -1)?;
    Ok(usize::try_from(head).unwrap_or_else(|_| head_length(key)))
}

fn fill(layer: &Layer) -> Value {
    let kind = FILLS.iter().find(|(key, _)| layer.block(key).is_some());
    let Some((kind, name)) = kind else {
        return Value::Void;
    };
    let content = described(layer, kind, head_length(kind));
    if content.is_void() {
        return content;
    }
    dictionary([("type", (*name).into()), ("data", content)]).into()
}

fn change(call: &Call, key: Option<[u8; 4]>, changes: &Value, head: usize) -> Result<Value> {
    let file: Rc<PsdFile> = call.native()?;
    let psd = file.loaded()?;
    let index: i64 = call.get(0)?;
    let layer = layer(&psd, index)?;
    let described = key.and_then(|key| Some((key, layer.descriptor(&key, head)?)));
    let (key, mut descriptor) =
        described.ok_or_else(|| Error::message("layer has no descriptor block for that key"))?;
    merge(&mut descriptor, changes)?;
    file.change(|psd| {
        let layer = psd.edit(index as usize);
        layer.map(|layer| layer.set_descriptor(&key, head, &descriptor))
    });
    Ok(Value::Void)
}

pub fn register(class: ClassBuilder) -> ClassBuilder {
    class
        .method("getLayerDescriptor", |call| {
            let psd = psd(call)?;
            let layer = layer(&psd, call.get(0)?)?;
            let Some(key) = key(&call.get::<String>(1)?) else {
                return Ok(Value::Void);
            };
            Ok(described(layer, &key, head_argument(call, 2, &key)?))
        })
        .method("getLayerDescriptorBytes", |call| {
            let psd = psd(call)?;
            let layer = layer(&psd, call.get(0)?)?;
            let block = key(&call.get::<String>(1)?).and_then(|key| layer.block(&key));
            Ok(block.map_or(Value::Void, |block| Value::Octet(block.content[..].into())))
        })
        .method("getLayerEffects", |call| {
            let psd = psd(call)?;
            Ok(described(
                layer(&psd, call.get(0)?)?,
                EFFECTS,
                head_length(EFFECTS),
            ))
        })
        .method("getLayerFill", |call| {
            Ok(fill(layer(&*psd(call)?, call.get(0)?)?))
        })
        .method("setLayerEffects", |call| {
            change(call, Some(*EFFECTS), call.arg(1), head_length(EFFECTS))
        })
        .method("setLayerDescriptor", |call| {
            let key = key(&call.get::<String>(1)?);
            let head = head_argument(call, 3, &key.unwrap_or_default())?;
            change(call, key, call.arg(2), head)
        })
}
