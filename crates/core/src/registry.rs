//! Windows のレジストリ。
//!
//! スクリプトの書いた値は、OS ではなく利用者のデータのフォルダーに残す。

use std::{collections::BTreeMap, io};

use krkrz_tjs2::Value;

use crate::{engine::engine, storage::USER_ROOT};

/// `HKEY_…` から始まらないキーの場所。
const DEFAULT_ROOT: &str = "HKEY_CURRENT_USER";

#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Number(u32),
    Text(String),
}

impl From<Data> for Value {
    fn from(data: Data) -> Self {
        match data {
            Data::Number(number) => i64::from(number).into(),
            Data::Text(text) => text.as_str().into(),
        }
    }
}

/// 値のある場所。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place<'a> {
    pub root: &'a str,
    pub key: &'a str,
    pub name: &'a str,
}

impl<'a> Place<'a> {
    fn parse(path: &'a str) -> Self {
        let (root, rest) = match path.split_once('\\') {
            Some((root, rest)) if root.to_ascii_uppercase().starts_with("HKEY_") => (root, rest),
            _ => (DEFAULT_ROOT, path.trim_start_matches('\\')),
        };
        let (key, name) = rest.rsplit_once('\\').unwrap_or(("", rest));
        Self { root, key, name }
    }

    /// 大文字と小文字を区別しない名前。
    fn identity(self) -> String {
        format!("{}\\{}\\{}", self.root, self.key, self.name).to_lowercase()
    }
}

/// 1 行に、名前、種類、値をタブで区切って並べたもの。
#[derive(Debug, Default, PartialEq)]
struct Written(BTreeMap<String, Data>);

impl Written {
    fn parse(content: &str) -> Self {
        let entries = content.lines().filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let (name, kind, value) = (parts.next()?, parts.next()?, parts.next()?);
            let data = match kind {
                "number" => Data::Number(value.parse().ok()?),
                "text" => Data::Text(unescape(value)),
                _ => return None,
            };
            Some((unescape(name), data))
        });
        Self(entries.collect())
    }

    fn format(&self) -> String {
        let lines = self.0.iter().map(|(name, data)| {
            let (kind, value) = match data {
                Data::Number(number) => ("number", number.to_string()),
                Data::Text(text) => ("text", escape(text)),
            };
            format!("{}\t{kind}\t{value}\n", escape(name))
        });
        lines.collect()
    }
}

const ESCAPES: [(char, char); 4] = [('\\', '\\'), ('\n', 'n'), ('\r', 'r'), ('\t', 't')];

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match ESCAPES.iter().find(|(plain, _)| *plain == character) {
            Some((_, letter)) => escaped.extend(['\\', *letter]),
            None => escaped.push(character),
        }
    }
    escaped
}

fn unescape(text: &str) -> String {
    let mut characters = text.chars();
    let mut plain = String::with_capacity(text.len());
    while let Some(character) = characters.next() {
        let escaped = (character == '\\').then(|| characters.next()).flatten();
        let found = escaped.and_then(|letter| ESCAPES.iter().find(|(_, known)| *known == letter));
        plain.push(found.map_or(character, |(plain, _)| *plain));
    }
    plain
}

fn file() -> String {
    format!("{USER_ROOT}registry.txt")
}

fn written() -> Written {
    let content = engine().storage.borrow_mut().read(&file()).unwrap_or_default();
    Written::parse(&String::from_utf8_lossy(&content))
}

/// スクリプトの書いた値がなければ、OS のものを読む。
pub fn read(path: &str) -> Option<Data> {
    let place = Place::parse(path);
    written()
        .0
        .remove(&place.identity())
        .or_else(|| engine().platform.read_registry(place))
}

pub fn write(path: &str, data: Data) -> io::Result<()> {
    let mut written = written();
    written.0.insert(Place::parse(path).identity(), data);
    engine()
        .storage
        .borrow_mut()
        .write(&file(), written.format().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_paths() {
        let place = Place::parse(r"HKEY_LOCAL_MACHINE\Software\a\b");
        assert_eq!(
            place,
            Place {
                root: "HKEY_LOCAL_MACHINE",
                key: r"Software\a",
                name: "b"
            }
        );
        assert_eq!(
            Place::parse(r"Software\X").identity(),
            Place::parse(r"hkey_current_user\SOFTWARE\x").identity()
        );
        assert_eq!(Place::parse("x").key, "");
    }

    #[test]
    fn restores_written_values() {
        let written = Written(BTreeMap::from([
            ("a\\n".into(), Data::Text("1\t2\r\n\\t".into())),
            ("b".into(), Data::Number(u32::MAX)),
        ]));
        assert_eq!(Written::parse(&written.format()), written);
    }
}
