//! スクリプトの値と、DLL の中での `tTJSVariant` や `tTJSString` との変換。

use krkrz_tjs2::{Object, Str, Value};

use super::object;
use crate::runtime::{Runtime, with};

const OBJECT: u32 = 1;
const STRING: u32 = 2;
const OCTET: u32 = 3;
const INTEGER: u32 = 4;
const REAL: u32 = 5;
/// `tTJSVariant` の中の、種類の場所。
const KIND: u32 = 8;
pub const VALUE_SIZE: u32 = 12;

// tTJSVariantString の中の場所。
const LONG_TEXT: u32 = 4;
const SHORT_TEXT: u32 = 8;
/// `tTJSVariantString` の中に直接入る文字数。
const SHORT_LENGTH: u32 = 21;
const LENGTH: u32 = 52;
const HINT: u32 = 60;
const STRING_SIZE: u32 = 64;

/// 文字列の実体。DLL の中では、空の文字列は 0 で表す。
impl Runtime {
    /// 参照が 1 つある、書き込める文字列を作る。
    pub fn create_buffer(&mut self, length: u32) -> u32 {
        let string = self.allocate(STRING_SIZE);
        if length > SHORT_LENGTH {
            let buffer = self.allocate((length + 1) * 2);
            self.memory().set_long(string + LONG_TEXT, buffer);
        }
        self.memory().set_long(string + LENGTH, length);
        string
    }

    pub fn create_string(&mut self, units: &[u16]) -> u32 {
        if units.is_empty() {
            return 0;
        }
        let string = self.create_buffer(units.len() as u32);
        let text = self.text_address(string);
        let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        self.memory().write_all(text, &bytes);
        string
    }

    /// 文字の並んでいる場所。
    pub fn text_address(&mut self, string: u32) -> u32 {
        if string == 0 {
            return self.empty_text();
        }
        match self.memory().long(string + LONG_TEXT) {
            0 => string + SHORT_TEXT,
            text => text,
        }
    }

    fn empty_text(&mut self) -> u32 {
        const NAME: &str = "空の文字列";
        self.find_function(NAME).unwrap_or_else(|| {
            let text = self.allocate(4);
            self.set_named_address(NAME, text);
            text
        })
    }

    pub fn string_length(&mut self, string: u32) -> u32 {
        if string == 0 {
            0
        } else {
            self.memory().long(string + LENGTH)
        }
    }

    /// 書き換えた後の文字列の、長さを数え直す。
    pub fn fix_length(&mut self, string: u32) {
        if string != 0 {
            let text = self.text_address(string);
            let length = self.memory().wide_text(text).len() as u32;
            self.memory().set_long(string + LENGTH, length);
        }
    }

    pub fn hint_address(&mut self, string: u32) -> u32 {
        if string == 0 { 0 } else { string + HINT }
    }

    pub fn string_units(&mut self, string: u32) -> Vec<u16> {
        let length = self.string_length(string);
        let text = self.text_address(string);
        let bytes = self.memory().slice(text, length * 2).unwrap_or_default();
        bytes
            .as_chunks()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect()
    }

    /// 参照はそのままで、中身を置き換える。
    pub fn set_string_units(&mut self, string: u32, units: &[u16]) {
        if string == 0 {
            return;
        }
        let old = self.memory().long(string + LONG_TEXT);
        self.release(old);
        let length = units.len() as u32;
        let buffer = if length > SHORT_LENGTH {
            self.allocate((length + 1) * 2)
        } else {
            0
        };
        self.memory().set_long(string + LONG_TEXT, buffer);
        self.memory().set_long(string + LENGTH, length);
        let text = self.text_address(string);
        let bytes: Vec<u8> = units
            .iter()
            .chain(&[0])
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        self.memory().write_all(text, &bytes);
    }

    pub fn add_string_reference(&mut self, string: u32) {
        if string != 0 {
            let count = self.memory().long(string);
            self.memory().set_long(string, count + 1);
        }
    }

    pub fn release_string(&mut self, string: u32) {
        if string == 0 {
            return;
        }
        // 数えられているのは、2 つ目からの参照。
        match self.memory().long(string) {
            0 => {
                let text = self.memory().long(string + LONG_TEXT);
                self.release(text);
                self.release(string);
            }
            count => self.memory().set_long(string, count - 1),
        }
    }

    pub fn string_is_shared(&mut self, string: u32) -> bool {
        string != 0 && self.memory().long(string) != 0
    }

    /// 参照が 1 つある `tTJSVariantOctet` を作る。空なら 0。
    pub fn create_octet(&mut self, bytes: &[u8]) -> u32 {
        if bytes.is_empty() {
            return 0;
        }
        let octet = self.allocate(12);
        let data = self.allocate(bytes.len() as u32);
        self.memory().write_all(data, bytes);
        for (index, value) in (0..).zip([bytes.len() as u32, 1, data]) {
            self.memory().set_long(octet + index * 4, value);
        }
        octet
    }

    pub fn octet_bytes(&mut self, octet: u32) -> Vec<u8> {
        if octet == 0 {
            return Vec::new();
        }
        let (length, data) = (self.memory().long(octet), self.memory().long(octet + 8));
        self.memory().slice(data, length).unwrap_or_default().to_vec()
    }

    pub fn add_octet_reference(&mut self, octet: u32) {
        if octet != 0 {
            let count = self.memory().long(octet + 4);
            self.memory().set_long(octet + 4, count + 1);
        }
    }

    pub fn release_octet(&mut self, octet: u32) {
        if octet == 0 {
            return;
        }
        let count = self.memory().long(octet + 4);
        if count > 1 {
            return self.memory().set_long(octet + 4, count - 1);
        }
        let data = self.memory().long(octet + 8);
        self.release(data);
        self.release(octet);
    }
}

/// 0 で終わる文字列を読む。
pub fn wide(address: u32) -> Str {
    if address == 0 {
        return Str::empty();
    }
    Str::from_units(with(|runtime| runtime.memory().wide_text(address)))
}

/// 0 で終わる、Shift_JIS の文字列を読む。
pub fn narrow(address: u32) -> Str {
    if address == 0 {
        return Str::empty();
    }
    let bytes = with(|runtime| runtime.memory().narrow_text(address));
    Str::from_units(krkrz_core::text::decode_shift_jis(&bytes))
}

/// `address` にある `tTJSString` を読む。
pub fn text(address: u32) -> Str {
    Str::from_units(with(|runtime| {
        let string = runtime.memory().long(address);
        runtime.string_units(string)
    }))
}

/// まだ何も入っていない場所に、`tTJSString` を作る。
pub fn write_text(address: u32, units: &[u16]) {
    with(|runtime| {
        let string = runtime.create_string(units);
        runtime.memory().set_long(address, string);
    });
}

/// `tTJSString` を置き換える。
pub fn assign_text(address: u32, units: &[u16]) {
    with(|runtime| {
        let old = runtime.memory().long(address);
        let string = runtime.create_string(units);
        runtime.memory().set_long(address, string);
        runtime.release_string(old);
    });
}

fn parts(address: u32) -> (u32, u32, u32) {
    with(|runtime| {
        let memory = runtime.memory();
        (
            memory.long(address + KIND),
            memory.long(address),
            memory.long(address + 4),
        )
    })
}

pub fn is_object(address: u32) -> bool {
    parts(address).0 == OBJECT
}

/// `address` にある `tTJSVariant` を読む。0 なら `Void`。
pub fn load(address: u32) -> Value {
    if address == 0 {
        return Value::Void;
    }
    let (kind, low, high) = parts(address);
    let whole = u64::from(high) << 32 | u64::from(low);
    match kind {
        OBJECT => Value::Object(object::find(low), object::find(high)),
        STRING => Str::from_units(with(|runtime| runtime.string_units(low))).into(),
        OCTET => Value::Octet(with(|runtime| runtime.octet_bytes(low)).into()),
        INTEGER => Value::Integer(whole as i64),
        REAL => Value::Real(f64::from_bits(whole)),
        _ => Value::Void,
    }
}

/// まだ何も入っていない場所に、`tTJSVariant` を作る。
pub fn create(address: u32, value: &Value) {
    let reference = |object: &Option<Object>| object.as_ref().map_or(0, object::reference);
    let (kind, low, high) = match value {
        Value::Void => (0, 0, 0),
        Value::Object(object, this) => (OBJECT, reference(object), reference(this)),
        Value::String(string) => (STRING, with(|runtime| runtime.create_string(string.units())), 0),
        Value::Octet(bytes) => (OCTET, with(|runtime| runtime.create_octet(bytes)), 0),
        Value::Integer(value) => (INTEGER, *value as u32, (*value >> 32) as u32),
        Value::Real(value) => {
            let bits = value.to_bits();
            (REAL, bits as u32, (bits >> 32) as u32)
        }
    };
    with(|runtime| {
        runtime.memory().set_long(address, low);
        runtime.memory().set_long(address + 4, high);
        runtime.memory().set_long(address + KIND, kind);
    });
}

/// 中身を片付けて、`Void` にする。
pub fn clear(address: u32) {
    let (kind, low, high) = parts(address);
    with(|runtime| runtime.memory().set_long(address + KIND, 0));
    match kind {
        OBJECT => [low, high].into_iter().for_each(object::release),
        STRING => with(|runtime| runtime.release_string(low)),
        OCTET => with(|runtime| runtime.release_octet(low)),
        _ => {}
    }
}

/// `tTJSVariant` を置き換える。0 なら何もしない。
pub fn assign(address: u32, value: &Value) {
    if address != 0 {
        clear(address);
        create(address, value);
    }
}

/// 中身をそのまま、もう 1 つ作る。
pub fn copy(from: u32, to: u32) {
    let (kind, low, high) = parts(from);
    match kind {
        OBJECT => [low, high].into_iter().for_each(object::add_reference),
        STRING => with(|runtime| runtime.add_string_reference(low)),
        OCTET => with(|runtime| runtime.add_octet_reference(low)),
        _ => {}
    }
    with(|runtime| {
        runtime.memory().set_long(to, low);
        runtime.memory().set_long(to + 4, high);
        runtime.memory().set_long(to + KIND, kind);
    });
}

/// 引数を DLL に渡せる形で並べ、終わったら片付ける。
pub struct Parameters {
    /// `tTJSVariant *` の並び。
    pub list: u32,
    count: u32,
}

impl Parameters {
    pub fn new(values: &[Value]) -> Self {
        let count = values.len() as u32;
        let list = with(|runtime| runtime.allocate(count * (4 + VALUE_SIZE) + 4));
        for (index, value) in (0..).zip(values) {
            let address = list + count * 4 + index * VALUE_SIZE;
            with(|runtime| runtime.memory().set_long(list + index * 4, address));
            create(address, value);
        }
        Self { list, count }
    }

    /// 先頭の値の場所。
    pub fn first(&self) -> u32 {
        self.list + self.count * 4
    }
}

impl Drop for Parameters {
    fn drop(&mut self) {
        for index in 0..self.count {
            clear(self.first() + index * VALUE_SIZE);
        }
        with(|runtime| runtime.release(self.list));
    }
}

/// `tTJSVariant **` の並びを読む。
pub fn load_list(count: i32, list: u32) -> Vec<Value> {
    let count = u32::try_from(count).unwrap_or(0);
    let address = |index: u32| with(|runtime| runtime.memory().long(list + index * 4));
    (0..count).map(|index| load(address(index))).collect()
}
