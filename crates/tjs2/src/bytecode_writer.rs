//! コンパイル済みスクリプト (`TJS2100`) の書き出し。

use std::rc::Rc;

use crate::{
    Error, Object, Result, Str, Value,
    bytecode::SIGNATURE,
    code::{Code, CodeKind},
};

/// 種類ごとに番号を付けた定数。
#[derive(Default)]
struct Constants {
    integers: Vec<i32>,
    longs: Vec<i64>,
    reals: Vec<u64>,
    strings: Vec<Str>,
    octets: Vec<Rc<[u8]>>,
}

fn index_of<T: PartialEq>(items: &mut Vec<T>, item: T) -> usize {
    items.iter().position(|known| *known == item).unwrap_or_else(|| {
        items.push(item);
        items.len() - 1
    })
}

fn put(output: &mut Vec<u8>, value: impl TryInto<i32>) -> Result<()> {
    let value = value
        .try_into()
        .map_err(|_| Error::message("スクリプトが大きすぎて、コンパイルした形にできません"))?;
    output.extend(value.to_le_bytes());
    Ok(())
}

fn put_short(output: &mut Vec<u8>, value: impl TryInto<i16>) -> Result<()> {
    let value = value
        .try_into()
        .map_err(|_| Error::message("スクリプトが大きすぎて、コンパイルした形にできません"))?;
    output.extend(value.to_le_bytes());
    Ok(())
}

fn align(output: &mut Vec<u8>) {
    output.resize(output.len().next_multiple_of(4), 0);
}

impl Constants {
    fn write(&self) -> Result<Vec<u8>> {
        let mut output = Vec::new();
        // 1 バイトと 2 バイトの整数は使わない。
        put(&mut output, 0)?;
        put(&mut output, 0)?;
        put(&mut output, self.integers.len())?;
        self.integers
            .iter()
            .for_each(|value| output.extend(value.to_le_bytes()));
        put(&mut output, self.longs.len())?;
        self.longs
            .iter()
            .for_each(|value| output.extend(value.to_le_bytes()));
        put(&mut output, self.reals.len())?;
        self.reals
            .iter()
            .for_each(|value| output.extend(value.to_le_bytes()));
        put(&mut output, self.strings.len())?;
        for text in &self.strings {
            put(&mut output, text.len())?;
            output.extend(text.units().iter().flat_map(|unit| unit.to_le_bytes()));
            align(&mut output);
        }
        put(&mut output, self.octets.len())?;
        for octet in &self.octets {
            put(&mut output, octet.len())?;
            output.extend(octet.iter());
            align(&mut output);
        }
        Ok(output)
    }
}

struct Entry {
    object: Object,
    code: Rc<Code>,
    /// この関数を宣言している関数の番号。
    parent: Option<usize>,
}

#[derive(Default)]
struct Writer {
    entries: Vec<Entry>,
    constants: Constants,
}

fn as_code(value: &Value) -> Option<(Object, Rc<Code>)> {
    let object = value.as_object()?;
    Some((object.clone(), object.code()?.clone()))
}

impl Writer {
    /// 参照している関数も含めて一覧に加える。
    fn collect(&mut self, object: &Object, parent: Option<usize>) {
        let Some(code) = object.code() else { return };
        if self.entries.iter().any(|entry| entry.object == *object) {
            return;
        }
        let index = self.entries.len();
        self.entries.push(Entry {
            object: object.clone(),
            code: code.clone(),
            parent,
        });
        for part in [&code.setter, &code.getter, &code.super_getter] {
            let part = part.borrow().clone();
            part.inspect(|part| self.collect(part, Some(index)));
        }
        // 宣言された関数は、定数としてではなく、メンバーとして属する先を親にする。
        let members = object.members().into_iter().map(|(_, value)| value);
        for (member, _) in members
            .chain(code.data.iter().cloned())
            .filter_map(|value| as_code(&value))
        {
            self.collect(&member, Some(index));
        }
    }

    fn index(&self, object: Option<&Object>) -> i32 {
        let position =
            object.and_then(|object| self.entries.iter().position(|entry| entry.object == *object));
        position.map_or(-1, |position| position as i32)
    }

    /// 定数の種類と番号。
    fn constant(&mut self, value: &Value) -> Result<(i16, usize)> {
        let constants = &mut self.constants;
        Ok(match value {
            Value::Void => (0, 0),
            Value::Object(None, _) => (1, 0),
            Value::String(text) => (3, index_of(&mut constants.strings, text.clone())),
            Value::Octet(octet) => (4, index_of(&mut constants.octets, octet.clone())),
            Value::Real(value) => (5, index_of(&mut constants.reals, value.to_bits())),
            Value::Integer(value) => match i32::try_from(*value) {
                Ok(value) => (8, index_of(&mut constants.integers, value)),
                Err(_) => (9, index_of(&mut constants.longs, *value)),
            },
            Value::Object(Some(object), _) => match usize::try_from(self.index(Some(object))) {
                Ok(index) => (2, index),
                Err(_) => return Err(Error::message("定数の配列や辞書は、コンパイルした形にできません")),
            },
        })
    }

    fn write_entry(&mut self, index: usize, with_positions: bool) -> Result<Vec<u8>> {
        let (object, code, parent) = {
            let entry = &self.entries[index];
            (entry.object.clone(), entry.code.clone(), entry.parent)
        };
        let mut output = Vec::new();
        put(&mut output, parent.map_or(-1, |parent| parent as i32))?;
        put(
            &mut output,
            index_of(&mut self.constants.strings, code.name.clone()),
        )?;
        put(
            &mut output,
            match code.kind {
                CodeKind::TopLevel => 0,
                CodeKind::Function => 1,
                CodeKind::ExprFunction => 2,
                CodeKind::Property => 3,
                CodeKind::Setter => 4,
                CodeKind::Getter => 5,
                CodeKind::Class => 6,
                CodeKind::SuperClassGetter => 7,
            },
        )?;
        put(&mut output, code.variables)?;
        put(&mut output, 0)?;
        put(&mut output, code.frames as i32 - 1)?;
        put(&mut output, code.args)?;
        put(&mut output, code.unnamed_rest)?;
        put(&mut output, code.rest_arg.map_or(-1, |index| index as i32))?;
        for part in [&code.setter, &code.getter, &code.super_getter] {
            put(&mut output, self.index(part.borrow().as_ref()))?;
        }
        let positions = if with_positions { &code.positions[..] } else { &[] };
        put(&mut output, positions.len())?;
        positions
            .iter()
            .for_each(|(at, _)| output.extend(at.to_le_bytes()));
        positions
            .iter()
            .for_each(|(_, source)| output.extend(source.to_le_bytes()));
        put(&mut output, code.code.len())?;
        code.code
            .iter()
            .try_for_each(|&word| put_short(&mut output, word))?;
        align(&mut output);
        put(&mut output, code.data.len())?;
        for value in &code.data {
            let (kind, index) = self.constant(value)?;
            put_short(&mut output, kind)?;
            // 番号は符号なしで読まれる。
            put_short(
                &mut output,
                u16::try_from(index)
                    .map(|index| index as i16)
                    .map_err(|_| Error::message("定数が多すぎます"))?,
            )?;
        }
        put(&mut output, code.super_positions.len())?;
        code.super_positions
            .iter()
            .try_for_each(|&position| put(&mut output, position))?;
        // 親のメンバーになるときの名前。
        let siblings = parent
            .map(|parent| self.entries[parent].object.members())
            .unwrap_or_default();
        let is_own = |value: &Value| as_code(value).is_some_and(|(member, _)| member == object);
        let names: Vec<_> = siblings
            .into_iter()
            .filter(|(_, value)| is_own(value))
            .map(|(name, _)| name)
            .collect();
        put(&mut output, names.len())?;
        for name in names {
            put(&mut output, index_of(&mut self.constants.strings, name))?;
            put(&mut output, index)?;
        }
        Ok(output)
    }
}

/// `program` を、読み込み直せるバイト列にする。`with_positions` なら、エラーの場所を調べる情報も含める。
pub fn write(program: &Object, with_positions: bool) -> Result<Vec<u8>> {
    let mut writer = Writer::default();
    writer.collect(program, None);
    let entries = (0..writer.entries.len())
        .map(|index| writer.write_entry(index, with_positions))
        .collect::<Result<Vec<_>>>()?;
    let constants = writer.constants.write()?;
    let mut objects = Vec::new();
    put(&mut objects, 0)?;
    put(&mut objects, entries.len())?;
    for entry in entries {
        objects.extend(b"TJS2");
        put(&mut objects, entry.len())?;
        objects.extend(entry);
    }
    // それぞれの大きさには、名前と大きさ自身の 8 バイトも含む。
    let (constants_size, objects_size) = (constants.len() + 8, objects.len() + 8);
    let mut output = SIGNATURE.to_vec();
    put(&mut output, SIGNATURE.len() + 4 + constants_size + objects_size)?;
    output.extend(b"DATA");
    put(&mut output, constants_size)?;
    output.extend(constants);
    output.extend(b"OBJS");
    put(&mut output, objects_size)?;
    output.extend(objects);
    Ok(output)
}
