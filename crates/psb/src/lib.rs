//! PSB 形式（`.scn`、`.pimg`、`.psb`）の読み込み。
//!
//! 全体を先に組み立てず、たどった部分だけを読む。壊れたファイルでも異常終了せず、エラーか空の値にする。

use std::{fmt, sync::Arc};

const MAGIC: [u8; 4] = *b"PSB\0";
const HEADER_LENGTH: usize = 40;

#[derive(Debug)]
pub struct Error(&'static str);

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "PSB: {}", self.0)
    }
}

impl std::error::Error for Error {}

/// 読み終えたファイル。複製しても中身は共有する。
#[derive(Clone)]
pub struct Document(Arc<Contents>);

struct Contents {
    bytes: Vec<u8>,
    names: Vec<String>,
    strings: Numbers,
    string_data: usize,
    chunk_offsets: Numbers,
    chunk_lengths: Numbers,
    chunk_data: usize,
    root: usize,
}

/// 同じ幅で並ぶ、符号のない整数。
#[derive(Clone, Copy, Default)]
struct Numbers {
    start: usize,
    count: usize,
    width: usize,
}

impl Numbers {
    /// 並びと、その直後の位置を返す。
    fn read(bytes: &[u8], at: usize) -> Option<(Self, usize)> {
        let count_width = usize::from(bytes.get(at)?.checked_sub(0xc)?);
        let count = unsigned(bytes, at + 1, count_width)?;
        let width_at = at + 1 + count_width;
        let width = usize::from(bytes.get(width_at)?.checked_sub(0xc)?);
        let start = width_at + 1;
        let end = start.checked_add(count.checked_mul(width)?)?;
        (width <= 8 && end <= bytes.len()).then_some((Self { start, count, width }, end))
    }

    fn get(&self, bytes: &[u8], index: usize) -> Option<usize> {
        (index < self.count).then(|| unsigned(bytes, self.start + index * self.width, self.width))?
    }
}

fn unsigned(bytes: &[u8], at: usize, width: usize) -> Option<usize> {
    let digits = bytes.get(at..at.checked_add(width)?)?;
    (width <= 8).then(|| {
        digits
            .iter()
            .rev()
            .fold(0, |value, digit| value << 8 | usize::from(*digit))
    })
}

fn signed(bytes: &[u8], at: usize, width: usize) -> Option<i64> {
    let digits = bytes.get(at..at + width)?;
    let first = if digits.last().is_some_and(|digit| digit & 0x80 != 0) {
        -1
    } else {
        0
    };
    Some(
        digits
            .iter()
            .rev()
            .fold(first, |value: i64, digit| value << 8 | i64::from(*digit)),
    )
}

/// 名前は、共通する先頭部分をまとめた木で表されている。葉から根へたどって組み立てる。
fn read_names(bytes: &[u8], at: usize) -> Option<Vec<String>> {
    let (bases, at) = Numbers::read(bytes, at)?;
    let (parents, at) = Numbers::read(bytes, at)?;
    let (leaves, _) = Numbers::read(bytes, at)?;
    let name = |index| {
        let mut name = Vec::new();
        let mut node = parents.get(bytes, leaves.get(bytes, index)?)?;
        while node != 0 {
            let parent = parents.get(bytes, node)?;
            name.push(node.checked_sub(bases.get(bytes, parent)?)? as u8);
            // 輪になった壊れた木で止まらなくなるのを防ぐ。
            if name.len() > parents.count {
                return None;
            }
            node = parent;
        }
        name.reverse();
        Some(String::from_utf8_lossy(&name).into_owned())
    };
    (0..leaves.count).map(name).collect()
}

impl Document {
    pub fn new(bytes: Vec<u8>) -> Result<Self, Error> {
        if !bytes.starts_with(&MAGIC) || bytes.len() < HEADER_LENGTH {
            return Err(Error("形式が違います"));
        }
        Self::parse(bytes).ok_or(Error("壊れています"))
    }

    fn parse(bytes: Vec<u8>) -> Option<Self> {
        let field = |index: usize| unsigned(&bytes, 8 + index * 4, 4);
        let numbers = |index| Numbers::read(&bytes, field(index)?).map(|(numbers, _)| numbers);
        let contents = Contents {
            names: read_names(&bytes, field(1)?)?,
            strings: numbers(2)?,
            string_data: field(3)?,
            chunk_offsets: numbers(4)?,
            chunk_lengths: numbers(5)?,
            chunk_data: field(6)?,
            root: field(7)?,
            bytes,
        };
        Some(Self(Arc::new(contents)))
    }

    pub fn root(&self) -> Value {
        self.value(self.0.root)
    }

    fn value(&self, at: usize) -> Value {
        self.read_value(at).unwrap_or(Value::Null)
    }

    fn read_value(&self, at: usize) -> Option<Value> {
        let contents = &*self.0;
        let bytes = &contents.bytes;
        let kind = *bytes.get(at)?;
        let at = at + 1;
        Some(match kind {
            2 => Value::Bool(false),
            3 => Value::Bool(true),
            0x04..=0x0c => Value::Integer(signed(bytes, at, usize::from(kind - 4))?),
            0x0d..=0x14 => {
                let (numbers, _) = Numbers::read(bytes, at - 1)?;
                let numbers = (0..numbers.count).filter_map(|index| numbers.get(bytes, index));
                Value::Numbers(numbers.map(|number| number as i64).collect())
            }
            0x15..=0x18 => {
                let index = unsigned(bytes, at, usize::from(kind - 0x14))?;
                let start = contents.string_data + contents.strings.get(bytes, index)?;
                let rest = bytes.get(start..)?;
                let length = rest.iter().position(|byte| *byte == 0).unwrap_or(rest.len());
                Value::String(String::from_utf8_lossy(&rest[..length]).into_owned())
            }
            0x19..=0x1c => {
                let index = unsigned(bytes, at, usize::from(kind - 0x18))?;
                let start = contents.chunk_data + contents.chunk_offsets.get(bytes, index)?;
                let length = contents.chunk_lengths.get(bytes, index)?;
                bytes.get(start..start.checked_add(length)?)?;
                Value::Chunk(Chunk {
                    document: self.clone(),
                    start,
                    length,
                })
            }
            0x1d => Value::Real(0.0),
            0x1e => Value::Real(f32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?).into()),
            0x1f => Value::Real(f64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?)),
            0x20 => {
                let (offsets, data) = Numbers::read(bytes, at)?;
                Value::List(List {
                    document: self.clone(),
                    offsets,
                    data,
                })
            }
            0x21 => {
                let (names, at) = Numbers::read(bytes, at)?;
                let (offsets, data) = Numbers::read(bytes, at)?;
                Value::Object(Object {
                    names,
                    items: List {
                        document: self.clone(),
                        offsets,
                        data,
                    },
                })
            }
            _ => Value::Null,
        })
    }
}

#[derive(Clone)]
pub enum Value {
    Null,
    Bool(bool),
    Integer(i64),
    Real(f64),
    String(String),
    Numbers(Vec<i64>),
    Chunk(Chunk),
    List(List),
    Object(Object),
}

impl Value {
    pub fn as_object(&self) -> Option<&Object> {
        if let Self::Object(object) = self {
            Some(object)
        } else {
            None
        }
    }

    pub fn as_list(&self) -> Option<&List> {
        if let Self::List(list) = self {
            Some(list)
        } else {
            None
        }
    }

    pub fn as_chunk(&self) -> Option<&Chunk> {
        if let Self::Chunk(chunk) = self {
            Some(chunk)
        } else {
            None
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        if let Self::String(text) = self {
            Some(text)
        } else {
            None
        }
    }
}

/// 画像などの、そのままの内容。
#[derive(Clone)]
pub struct Chunk {
    document: Document,
    start: usize,
    length: usize,
}

impl Chunk {
    pub fn bytes(&self) -> &[u8] {
        &self.document.0.bytes[self.start..self.start + self.length]
    }
}

#[derive(Clone)]
pub struct List {
    document: Document,
    offsets: Numbers,
    data: usize,
}

impl List {
    pub fn len(&self) -> usize {
        self.offsets.count
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, index: usize) -> Option<Value> {
        let offset = self.offsets.get(&self.document.0.bytes, index)?;
        Some(self.document.value(self.data.checked_add(offset)?))
    }

    pub fn iter(&self) -> impl Iterator<Item = Value> + '_ {
        (0..self.len()).filter_map(|index| self.get(index))
    }
}

#[derive(Clone)]
pub struct Object {
    names: Numbers,
    items: List,
}

impl Object {
    fn name(&self, index: usize) -> &str {
        let contents = &*self.items.document.0;
        let name = self
            .names
            .get(&contents.bytes, index)
            .and_then(|index| contents.names.get(index));
        name.map_or("", String::as_str)
    }

    pub fn len(&self) -> usize {
        self.names.count
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, name: &str) -> Option<Value> {
        (0..self.len())
            .find(|index| self.name(*index) == name)
            .and_then(|index| self.items.get(index))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, Value)> + '_ {
        (0..self.len()).filter_map(|index| Some((self.name(index), self.items.get(index)?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(values: &[u8]) -> Vec<u8> {
        [&[0x0d, values.len() as u8, 0x0d], values].concat()
    }

    /// `{ "a": -2, "b": ["xy", <12 34>] }` を表すファイル。
    fn sample() -> Vec<u8> {
        // 根の節は 0 番で、文字 `c` の節は 1 + c 番。その葉（終わりの印）は 200 番と 201 番。
        let mut bases = vec![0; 202];
        let mut parents = vec![0; 202];
        bases[0] = 1;
        for (letter, leaf) in [(b'a', 200), (b'b', 201)] {
            bases[1 + letter as usize] = leaf;
            parents[leaf as usize] = 1 + letter;
        }
        let names = [numbers(&bases), numbers(&parents), numbers(&[200, 201])].concat();
        let list = [vec![0x20], numbers(&[0, 2]), vec![0x15, 0], vec![0x19, 0]].concat();
        let root = [
            vec![0x21],
            numbers(&[0, 1]),
            numbers(&[0, 2]),
            vec![0x05, 0xfe],
            list,
        ]
        .concat();
        let parts = [
            names,
            numbers(&[0]),
            b"xy\0".to_vec(),
            numbers(&[0]),
            numbers(&[2]),
            vec![0x12, 0x34],
            root,
        ];
        let mut file = [&MAGIC[..], &[3, 0, 0, 0], &[0; 4]].concat();
        let mut at = HEADER_LENGTH as u32 + 4;
        for part in &parts {
            file.extend(at.to_le_bytes());
            at += part.len() as u32;
        }
        file.resize(HEADER_LENGTH + 4, 0);
        file.extend(parts.concat());
        file
    }

    #[test]
    fn reads_nested_values() {
        let document = Document::new(sample()).unwrap();
        let root = document.root();
        let root = root.as_object().unwrap();
        assert_eq!(root.iter().map(|(name, _)| name).collect::<Vec<_>>(), ["a", "b"]);
        assert!(matches!(root.get("a"), Some(Value::Integer(-2))));
        let list = root.get("b").unwrap();
        let list = list.as_list().unwrap();
        assert_eq!(list.get(0).unwrap().as_str(), Some("xy"));
        assert_eq!(list.get(1).unwrap().as_chunk().unwrap().bytes(), [0x12, 0x34]);
    }

    #[test]
    fn survives_broken_files() {
        let bytes = sample();
        for index in 0..bytes.len() {
            let mut broken = bytes.clone();
            broken[index] ^= 0xff;
            if let Ok(document) = Document::new(broken) {
                let root = document.root();
                root.as_object().into_iter().flat_map(Object::iter).for_each(drop);
            }
            let _ = Document::new(bytes[..index].to_vec());
        }
    }
}
