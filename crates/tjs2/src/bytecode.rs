//! コンパイル済みスクリプト (`TJS2100`) の読み込み。

use std::{cell::RefCell, rc::Rc};

use crate::{
    Error, Object, Result, Str, Value,
    code::{Code, CodeKind, Script},
    object::Kind,
};

pub const SIGNATURE: &[u8; 8] = b"TJS2100\0";

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(count).filter(|&end| end <= self.bytes.len());
        let end = end.ok_or_else(|| Error::message("コンパイル済みスクリプトが壊れています"))?;
        let taken = &self.bytes[self.at..end];
        self.at = end;
        Ok(taken)
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn count(&mut self) -> Result<usize> {
        usize::try_from(self.i32()?).map_err(|_| Error::message("コンパイル済みスクリプトが壊れています"))
    }

    fn array<const SIZE: usize, T>(&mut self, count: usize, convert: fn([u8; SIZE]) -> T) -> Result<Vec<T>> {
        let bytes = self.take(count.saturating_mul(SIZE))?;
        Ok(bytes
            .as_chunks::<SIZE>()
            .0
            .iter()
            .map(|chunk| convert(*chunk))
            .collect())
    }

    fn align(&mut self) -> Result<()> {
        self.take(self.at.wrapping_neg() % 4).map(|_| ())
    }
}

struct Constants {
    bytes: Vec<u8>,
    shorts: Vec<i16>,
    integers: Vec<i32>,
    longs: Vec<i64>,
    reals: Vec<f64>,
    strings: Vec<Str>,
    octets: Vec<Rc<[u8]>>,
}

impl Constants {
    fn read(reader: &mut Reader) -> Result<Self> {
        let count = reader.count()?;
        let bytes = reader.take(count)?.to_vec();
        reader.align()?;
        let count = reader.count()?;
        let shorts = reader.array(count, i16::from_le_bytes)?;
        reader.align()?;
        let count = reader.count()?;
        let integers = reader.array(count, i32::from_le_bytes)?;
        let count = reader.count()?;
        let longs = reader.array(count, i64::from_le_bytes)?;
        let count = reader.count()?;
        let reals = reader.array(count, f64::from_le_bytes)?;
        let strings = (0..reader.count()?)
            .map(|_| {
                let length = reader.count()?;
                let units = reader.array(length, u16::from_le_bytes)?;
                reader.align()?;
                Ok(Str::from_units(units))
            })
            .collect::<Result<_>>()?;
        let octets = (0..reader.count()?)
            .map(|_| {
                let length = reader.count()?;
                let octet = reader.take(length)?.into();
                reader.align()?;
                Ok(octet)
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            bytes,
            shorts,
            integers,
            longs,
            reals,
            strings,
            octets,
        })
    }

    fn string(&self, index: i32) -> Option<Str> {
        self.strings.get(usize::try_from(index).ok()?).cloned()
    }
}

/// 読み込んだだけの関数。参照先の関数ができてから `Object` にする。
struct Raw {
    parent: i32,
    name: Str,
    kind: CodeKind,
    variables: usize,
    frames: usize,
    args: usize,
    unnamed_rest: usize,
    rest_arg: Option<usize>,
    setter: i32,
    getter: i32,
    super_getter: i32,
    positions: Vec<(u32, u32)>,
    code: Vec<i32>,
    data: Vec<(i16, i16)>,
    super_positions: Vec<usize>,
    properties: Vec<(i32, i32)>,
}

fn read_raw(reader: &mut Reader, constants: &Constants) -> Result<Raw> {
    if reader.take(4)? != b"TJS2" {
        return Err(Error::message("コンパイル済みスクリプトが壊れています"));
    }
    reader.i32()?;
    let parent = reader.i32()?;
    let name = constants.string(reader.i32()?).unwrap_or_else(Str::empty);
    let kind = match reader.i32()? {
        0 => CodeKind::TopLevel,
        1 => CodeKind::Function,
        2 => CodeKind::ExprFunction,
        3 => CodeKind::Property,
        4 => CodeKind::Setter,
        5 => CodeKind::Getter,
        6 => CodeKind::Class,
        7 => CodeKind::SuperClassGetter,
        _ => return Err(Error::message("コンパイル済みスクリプトが壊れています")),
    };
    let variables = reader.count()? + reader.count()?;
    let frames = reader.count()? + 1;
    let args = reader.count()?;
    let unnamed_rest = usize::try_from(reader.i32()?).unwrap_or(0);
    let rest_arg = usize::try_from(reader.i32()?).ok();
    let (setter, getter, super_getter) = (reader.i32()?, reader.i32()?, reader.i32()?);
    let count = reader.count()?;
    let code_positions = reader.array(count, u32::from_le_bytes)?;
    let source_positions = reader.array(count, u32::from_le_bytes)?;
    let count = reader.count()?;
    let code = reader.array(count, |bytes| i32::from(i16::from_le_bytes(bytes)))?;
    reader.align()?;
    let count = reader.count()?;
    let data = reader.array::<4, _>(count, |[a, b, c, d]| {
        (i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d]))
    })?;
    let count = reader.count()?;
    let super_positions = reader.array(count, |bytes| i32::from_le_bytes(bytes) as usize)?;
    let count = reader.count()?;
    let properties = reader.array::<8, _>(count, |bytes| {
        let (name, object) = bytes.split_at(4);
        (
            i32::from_le_bytes(name.try_into().unwrap()),
            i32::from_le_bytes(object.try_into().unwrap()),
        )
    })?;
    Ok(Raw {
        parent,
        name,
        kind,
        variables,
        frames,
        args,
        unnamed_rest,
        rest_arg,
        setter,
        getter,
        super_getter,
        positions: code_positions.into_iter().zip(source_positions).collect(),
        code,
        data,
        super_positions,
        properties,
    })
}

/// 命令列を作りながら、参照している関数も作る。
struct Builder<'a> {
    raws: &'a [Raw],
    constants: &'a Constants,
    script: Rc<Script>,
    objects: Vec<Option<Object>>,
}

impl Builder<'_> {
    fn object(&mut self, index: i32) -> Result<Option<Object>> {
        let Ok(index) = usize::try_from(index) else {
            return Ok(None);
        };
        let Some(raw) = self.raws.get(index) else {
            return Err(Error::message("コンパイル済みスクリプトが壊れています"));
        };
        if let Some(object) = &self.objects[index] {
            return Ok(Some(object.clone()));
        }
        let data = raw
            .data
            .iter()
            .map(|&(kind, index)| self.constant(kind, index))
            .collect::<Result<_>>()?;
        let mut parent = usize::try_from(raw.parent)
            .ok()
            .and_then(|parent| self.raws.get(parent));
        let mut class_name = None;
        while let Some(raw) = parent {
            if raw.kind == CodeKind::Class {
                class_name = Some(raw.name.clone());
                break;
            }
            parent = usize::try_from(raw.parent)
                .ok()
                .and_then(|parent| self.raws.get(parent));
        }
        let code = Code {
            name: raw.name.clone(),
            kind: raw.kind,
            class_name,
            code: raw.code.clone().into(),
            data,
            variables: raw.variables,
            frames: raw.frames,
            args: raw.args,
            rest_arg: raw.rest_arg,
            unnamed_rest: raw.unnamed_rest,
            setter: RefCell::new(self.object(raw.setter)?),
            getter: RefCell::new(self.object(raw.getter)?),
            super_getter: RefCell::new(self.object(raw.super_getter)?),
            super_positions: raw.super_positions.clone(),
            positions: raw.positions.clone(),
            script: self.script.clone(),
        };
        let object = Object::new(Kind::Code(Rc::new(code)));
        self.objects[index] = Some(object.clone());
        Ok(Some(object))
    }

    /// 関数を、宣言されている関数やクラスのメンバーにする。
    fn register_members(&mut self) -> Result<()> {
        for raw in self.raws {
            let Some(parent) = self.object(raw.parent)? else {
                continue;
            };
            for &(name, member) in &raw.properties {
                if let (Some(name), Some(member)) = (self.constants.string(name), self.object(member)?) {
                    parent.put(name, Value::bound(member, None), 0);
                }
            }
        }
        Ok(())
    }

    fn constant(&mut self, kind: i16, index: i16) -> Result<Value> {
        let constants = self.constants;
        let at = usize::from(index as u16);
        let value = match kind {
            0 => Some(Value::Void),
            1 => Some(Value::NULL),
            2 | 10 => self
                .object(i32::from(index as u16))?
                .map(|object| Value::bound(object, None)),
            3 => constants.strings.get(at).cloned().map(Value::String),
            4 => constants.octets.get(at).cloned().map(Value::Octet),
            5 => constants.reals.get(at).copied().map(Value::Real),
            6 => constants
                .bytes
                .get(at)
                .map(|&value| Value::Integer(i64::from(value as i8))),
            7 => constants
                .shorts
                .get(at)
                .map(|&value| Value::Integer(i64::from(value))),
            8 => constants
                .integers
                .get(at)
                .map(|&value| Value::Integer(i64::from(value))),
            9 => constants.longs.get(at).copied().map(Value::Integer),
            _ => None,
        };
        value.ok_or_else(|| Error::message("コンパイル済みスクリプトが壊れています"))
    }
}

/// 最上位の処理を返す。何も実行しないスクリプトでは `None`。
pub fn load(bytes: &[u8], name: &str) -> Result<Option<Object>> {
    let mut reader = Reader { bytes, at: 0 };
    if reader.take(8)? != SIGNATURE {
        return Err(Error::message("コンパイル済みスクリプトではありません"));
    }
    reader.i32()?;
    let broken = || Error::message("コンパイル済みスクリプトが壊れています");
    if reader.take(4)? != b"DATA" {
        return Err(broken());
    }
    let size = reader.count()?;
    let constants = Constants::read(&mut reader)?;
    reader.at = 12 + size;
    if reader.take(4)? != b"OBJS" {
        return Err(broken());
    }
    reader.i32()?;
    let top_level = reader.i32()?;
    let raws = (0..reader.count()?)
        .map(|_| read_raw(&mut reader, &constants))
        .collect::<Result<Vec<_>>>()?;
    let script = Rc::new(Script {
        name: name.into(),
        line_starts: Vec::new(),
        lines_before: 0,
    });
    let objects = vec![None; raws.len()];
    let mut builder = Builder {
        raws: &raws,
        constants: &constants,
        script,
        objects,
    };
    builder.register_members()?;
    builder.object(top_level)
}
