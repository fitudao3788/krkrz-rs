//! PSD の値と、スクリプトの値との変換。

use krkrz_graphics::Rect;
use krkrz_tjs2::{Object, Result, Value};

/// 番号の順に並べた、合成方法の名前と印、近い `ltPs…` の番号。
pub const BLENDS: [(&str, &[u8; 4], i64); 28] = [
    ("normal", b"norm", 13),
    ("dissolve", b"diss", 13),
    ("darken", b"dark", 25),
    ("multiply", b"mul ", 16),
    ("color_burn", b"idiv", 23),
    ("linear_burn", b"lbrn", 15),
    ("lighten", b"lite", 24),
    ("screen", b"scrn", 17),
    ("color_dodge", b"div ", 21),
    ("linear_dodge", b"lddg", 14),
    ("overlay", b"over", 18),
    ("soft_light", b"sLit", 20),
    ("hard_light", b"hLit", 19),
    ("vivid_light", b"vLit", 13),
    ("linear_light", b"lLit", 13),
    ("pin_light", b"pLit", 13),
    ("hard_mix", b"hMix", 13),
    ("difference", b"diff", 26),
    ("exclusion", b"smud", 28),
    ("hue", b"hue ", 13),
    ("saturation", b"sat ", 13),
    ("color", b"colr", 13),
    ("luminosity", b"lum ", 13),
    ("pass_through", b"pass", 13),
    ("darker_color", b"dkCl", 13),
    ("lighter_color", b"lgCl", 13),
    ("subtract", b"fsub", 13),
    ("divide", b"fdiv", 13),
];

pub fn dictionary<const COUNT: usize>(members: [(&str, Value); COUNT]) -> Object {
    let dictionary = Object::dictionary();
    for (name, value) in members {
        dictionary.define(name, value);
    }
    dictionary
}

pub fn list(values: impl Iterator<Item = impl Into<Value>>) -> Value {
    Object::array(values.map(Into::into).collect()).into()
}

pub fn int(value: impl Into<i64>) -> Value {
    value.into().into()
}

pub fn define_area(target: &Object, area: Rect) {
    for (name, value) in [
        ("left", area.left),
        ("top", area.top),
        ("right", area.right),
        ("bottom", area.bottom),
    ] {
        target.define(name, int(value));
    }
}

/// 省かれていない項目。
pub fn member(value: &Value, name: &str) -> Result<Option<Value>> {
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    Ok(Some(object.get(name)?).filter(|value| !value.is_void()))
}

/// 配列でなければ `None`。
pub fn elements(value: &Value) -> Option<Vec<Value>> {
    Some(value.as_object()?.items()?.borrow().clone())
}

pub fn reals(value: &Value) -> Result<Vec<f64>> {
    elements(value)
        .unwrap_or_default()
        .iter()
        .map(Value::real)
        .collect()
}

/// 4 文字の名前。
pub fn key(name: &str) -> Option<[u8; 4]> {
    name.as_bytes().try_into().ok()
}

pub fn key_name(key: &[u8]) -> Value {
    String::from_utf8_lossy(key).as_ref().into()
}

/// 見つからなければ `-1` とする番号。
pub fn number_or_none(index: Option<usize>) -> Value {
    int(index.map_or(-1, |index| index as i64))
}
