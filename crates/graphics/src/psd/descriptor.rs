//! 名前の付いた値を入れ子に並べた、付加情報の形式。読んだものを、そのまま書き戻せる。

use std::{fmt, io};

use super::{reader::Reader, writer::Writer};
use crate::{Rect, load::invalid};

/// 壊れたファイルで、際限なく入れ子をたどらないための上限。
const MAX_DEPTH: usize = 32;

/// 項目や種類の名前。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Key {
    pub(super) name: Vec<u8>,
    /// 4 文字でも、長さを省かずに書いてある。
    is_long: bool,
}

impl Key {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            is_long: false,
        }
    }

    pub fn is(&self, name: &str) -> bool {
        self.name == name.as_bytes()
    }

    fn read(reader: &mut Reader) -> io::Result<Self> {
        let length = reader.long()? as usize;
        Ok(Self {
            name: reader.take(if length == 0 { 4 } else { length })?.into(),
            is_long: length == 4,
        })
    }

    fn write(&self, out: &mut Vec<u8>) {
        if self.name.len() == 4 && !self.is_long {
            out.long(0);
            out.extend(&self.name);
        } else {
            out.sized(&self.name);
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(&String::from_utf8_lossy(&self.name))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Descriptor {
    name: Vec<u16>,
    pub(super) class: Key,
    items: Vec<(Key, Item)>,
}

#[derive(Clone, Debug)]
pub enum Item {
    Integer(i32),
    Large(i64),
    Real(f64),
    /// 単位の付いた値。
    Measure([u8; 4], f64),
    Measures([u8; 4], Vec<f64>),
    Bool(bool),
    Text(Vec<u16>),
    /// 種類と、選ばれているものの名前。
    Choice(Key, Key),
    List(Vec<Item>),
    /// `true` なら、文書全体で共通のもの。
    Descriptor(bool, Descriptor),
    /// 要素の数と、項目ごとに並べた値。
    Table(u32, Descriptor),
    Class([u8; 4], Vec<u16>, Key),
    Raw(Vec<u8>),
    Alias(Vec<u8>),
    /// 中身を解釈せずに残したもの。
    Reference(Vec<u8>),
}

fn deeper(depth: usize) -> io::Result<usize> {
    depth.checked_sub(1).ok_or_else(|| invalid("入れ子が深すぎます"))
}

pub fn decode(units: &[u16]) -> String {
    String::from_utf16_lossy(units).trim_end_matches('\0').into()
}

impl Descriptor {
    pub fn read(reader: &mut Reader) -> io::Result<Self> {
        Self::read_within(reader, MAX_DEPTH)
    }

    fn read_within(reader: &mut Reader, depth: usize) -> io::Result<Self> {
        let depth = deeper(depth)?;
        let (name, class) = (reader.units()?, Key::read(reader)?);
        let mut items = Vec::new();
        for _ in 0..reader.long()? {
            items.push((Key::read(reader)?, Item::read(reader, depth)?));
        }
        Ok(Self { name, class, items })
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        out.text(&self.name);
        self.class.write(out);
        out.long(self.items.len() as u32);
        for (key, item) in &self.items {
            key.write(out);
            item.write(out);
        }
    }

    pub fn items(&self) -> &[(Key, Item)] {
        &self.items
    }

    pub fn items_mut(&mut self) -> &mut [(Key, Item)] {
        &mut self.items
    }

    pub fn get(&self, name: &str) -> Option<&Item> {
        self.items
            .iter()
            .find(|(key, _)| key.is(name))
            .map(|(_, item)| item)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Item> {
        let mut items = self.items.iter_mut();
        items.find(|(key, _)| key.is(name)).map(|(_, item)| item)
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.get(name)?.number()
    }

    pub fn integer(&self, name: &str) -> Option<i64> {
        match self.get(name)? {
            Item::Large(value) => Some(*value),
            item => item.number().map(|value| value as i64),
        }
    }

    pub fn flag(&self, name: &str) -> Option<bool> {
        match self.get(name)? {
            Item::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn text(&self, name: &str) -> String {
        match self.get(name) {
            Some(Item::Text(text)) => decode(text),
            _ => String::new(),
        }
    }

    /// 選ばれているものの名前。
    pub fn choice(&self, name: &str) -> &[u8] {
        match self.get(name) {
            Some(Item::Choice(_, choice)) => &choice.name,
            _ => &[],
        }
    }

    pub fn child(&self, name: &str) -> Option<&Self> {
        self.get(name)?.descriptor()
    }

    pub fn area(&self, name: &str) -> Rect {
        let Some(sides) = self.child(name) else {
            return Rect::default();
        };
        let side = |name: &str| sides.integer(name).unwrap_or(0) as i32;
        Rect {
            left: side("Left"),
            top: side("Top "),
            right: side("Rght"),
            bottom: side("Btom"),
        }
    }

    pub fn list(&self, name: &str) -> &[Item] {
        match self.get(name) {
            Some(Item::List(items)) => items,
            _ => &[],
        }
    }
}

impl Item {
    pub fn descriptor(&self) -> Option<&Descriptor> {
        match self {
            Self::Descriptor(_, descriptor) => Some(descriptor),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Integer(value) => Some((*value).into()),
            Self::Large(value) => Some(*value as f64),
            Self::Real(value) | Self::Measure(_, value) => Some(*value),
            _ => None,
        }
    }

    fn read(reader: &mut Reader, depth: usize) -> io::Result<Self> {
        let kind = reader.array()?;
        Ok(match &kind {
            b"long" => Self::Integer(reader.int()?),
            b"comp" => Self::Large(i64::from_be_bytes(reader.array()?)),
            b"doub" => Self::Real(reader.double()?),
            b"UntF" => Self::Measure(reader.array()?, reader.double()?),
            b"UnFl" => {
                let unit = reader.array()?;
                let values = (0..reader.long()?).map(|_| reader.double());
                Self::Measures(unit, values.collect::<io::Result<_>>()?)
            }
            b"bool" => Self::Bool(reader.byte()? != 0),
            b"TEXT" => Self::Text(reader.units()?),
            b"enum" => Self::Choice(Key::read(reader)?, Key::read(reader)?),
            b"VlLs" => {
                let depth = deeper(depth)?;
                let items = (0..reader.long()?).map(|_| Self::read(reader, depth));
                Self::List(items.collect::<io::Result<_>>()?)
            }
            b"Objc" | b"GlbO" => Self::Descriptor(&kind == b"GlbO", Descriptor::read_within(reader, depth)?),
            b"ObAr" => Self::Table(reader.long()?, Descriptor::read_within(reader, depth)?),
            b"type" | b"GlbC" => Self::Class(kind, reader.units()?, Key::read(reader)?),
            b"tdta" | b"alis" => {
                let length = reader.length(false)?;
                let bytes = reader.take(length)?.into();
                if &kind == b"tdta" {
                    Self::Raw(bytes)
                } else {
                    Self::Alias(bytes)
                }
            }
            b"obj " => {
                let start = *reader;
                skip_reference(reader)?;
                Self::Reference(start.rest()[..reader.place() - start.place()].into())
            }
            kind => {
                return Err(invalid(format!(
                    "付加情報の種類 {} が不明です",
                    kind.escape_ascii()
                )));
            }
        })
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Integer(value) => {
                out.extend(b"long");
                out.int(*value);
            }
            Self::Large(value) => {
                out.extend(b"comp");
                out.extend(value.to_be_bytes());
            }
            Self::Real(value) => {
                out.extend(b"doub");
                out.double(*value);
            }
            Self::Measure(unit, value) => {
                out.extend(b"UntF");
                out.extend(unit);
                out.double(*value);
            }
            Self::Measures(unit, values) => {
                out.extend(b"UnFl");
                out.extend(unit);
                out.long(values.len() as u32);
                values.iter().for_each(|value| out.double(*value));
            }
            Self::Bool(value) => {
                out.extend(b"bool");
                out.push((*value).into());
            }
            Self::Text(text) => {
                out.extend(b"TEXT");
                out.text(text);
            }
            Self::Choice(kind, choice) => {
                out.extend(b"enum");
                kind.write(out);
                choice.write(out);
            }
            Self::List(items) => {
                out.extend(b"VlLs");
                out.long(items.len() as u32);
                items.iter().for_each(|item| item.write(out));
            }
            Self::Descriptor(is_global, descriptor) => {
                out.extend(if *is_global { b"GlbO" } else { b"Objc" });
                descriptor.write(out);
            }
            Self::Table(count, columns) => {
                out.extend(b"ObAr");
                out.long(*count);
                columns.write(out);
            }
            Self::Class(kind, name, class) => {
                out.extend(kind);
                out.text(name);
                class.write(out);
            }
            Self::Raw(bytes) => {
                out.extend(b"tdta");
                out.sized(bytes);
            }
            Self::Alias(bytes) => {
                out.extend(b"alis");
                out.sized(bytes);
            }
            Self::Reference(bytes) => {
                out.extend(b"obj ");
                out.extend(bytes);
            }
        }
    }
}

fn skip_reference(reader: &mut Reader) -> io::Result<()> {
    for _ in 0..reader.long()? {
        let kind = reader.array()?;
        // 名前の後に続く、名前の数と 4 バイトの値の有無。
        let (has_name, keys, has_value) = match &kind {
            b"prop" => (true, 2, false),
            b"Clss" => (true, 1, false),
            b"Enmr" => (true, 3, false),
            b"rele" => (true, 1, true),
            b"Idnt" | b"indx" => (false, 0, true),
            b"name" => (true, 0, false),
            _ => return Err(invalid("参照の種類が不明です")),
        };
        if has_name {
            reader.units()?;
        }
        for _ in 0..keys {
            Key::read(reader)?;
        }
        if has_value {
            reader.long()?;
        }
    }
    Ok(())
}

#[cfg(test)]
impl Descriptor {
    pub fn with(class: &str, items: Vec<(&str, Item)>) -> Self {
        Self {
            name: Vec::new(),
            class: Key::new(class),
            items: items
                .into_iter()
                .map(|(name, item)| (Key::new(name), item))
                .collect(),
        }
    }
}
