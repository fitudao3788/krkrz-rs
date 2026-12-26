//! UTF-16 の文字列。

use std::{
    cell::Cell,
    cmp::Ordering,
    fmt,
    hash::{BuildHasherDefault, Hash, Hasher},
    rc::Rc,
};

/// TJS の文字列。原作と同じく UTF-16 の単位で数える。
#[derive(Clone)]
pub struct Str(Rc<Inner>);

struct Inner {
    /// 0 は未計算を表す。
    hash: Cell<u32>,
    units: Box<[u16]>,
}

impl Str {
    pub fn from_units(units: impl Into<Box<[u16]>>) -> Self {
        Self(Rc::new(Inner {
            hash: Cell::new(0),
            units: units.into(),
        }))
    }

    pub fn empty() -> Self {
        thread_local!(static EMPTY: Str = Str::from_units(Vec::new()));
        EMPTY.with(Clone::clone)
    }

    pub fn units(&self) -> &[u16] {
        &self.0.units
    }

    pub fn len(&self) -> usize {
        self.0.units.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.units.is_empty()
    }

    pub fn concat(&self, other: &Str) -> Self {
        if self.is_empty() {
            return other.clone();
        }
        if other.is_empty() {
            return self.clone();
        }
        Self::from_units([self.units(), other.units()].concat())
    }

    pub fn eq_str(&self, other: &str) -> bool {
        self.units().iter().copied().eq(other.encode_utf16())
    }

    fn hash_value(&self) -> u32 {
        let cached = self.0.hash.get();
        if cached != 0 {
            return cached;
        }
        let hash = self
            .units()
            .iter()
            .fold(0x811c_9dc5u32, |hash, &unit| {
                (hash ^ u32::from(unit)).wrapping_mul(0x0100_0193)
            })
            .max(1);
        self.0.hash.set(hash);
        hash
    }
}

impl From<&str> for Str {
    fn from(text: &str) -> Self {
        Self::from_units(text.encode_utf16().collect::<Vec<_>>())
    }
}

impl From<String> for Str {
    fn from(text: String) -> Self {
        text.as_str().into()
    }
}

impl From<&String> for Str {
    fn from(text: &String) -> Self {
        text.as_str().into()
    }
}

impl PartialEq for Str {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
            || (self.len() == other.len()
                && self.hash_value() == other.hash_value()
                && self.units() == other.units())
    }
}

impl Eq for Str {}

impl PartialOrd for Str {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Str {
    fn cmp(&self, other: &Self) -> Ordering {
        self.units().cmp(other.units())
    }
}

impl Hash for Str {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u32(self.hash_value());
    }
}

impl fmt::Display for Str {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for character in char::decode_utf16(self.units().iter().copied()) {
            fmt::Write::write_char(formatter, character.unwrap_or(char::REPLACEMENT_CHARACTER))?;
        }
        Ok(())
    }
}

impl fmt::Debug for Str {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}", self.to_string())
    }
}

/// `Str` が計算済みのハッシュをそのまま使う。
#[derive(Default)]
pub struct StrHasher(u64);

impl Hasher for StrHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.0 = u64::from(value).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

pub type StrMap<V> = indexmap::IndexMap<Str, V, BuildHasherDefault<StrHasher>>;

impl Default for Str {
    fn default() -> Self {
        Self::empty()
    }
}
