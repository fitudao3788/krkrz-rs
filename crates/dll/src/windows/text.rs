//! 文字コードと、文字の種類を扱う関数。

use krkrz_core::text;
use krkrz_tjs2::Result;

use super::{TRUE, fail};
use crate::runtime::{Arguments, HostFunction, with};

const SHIFT_JIS: u32 = 932;
const UTF8: u32 = 65001;
const JAPANESE: u64 = 0x411;
const TOO_SMALL: u32 = 122;

/// 0 から 3 は、その環境の普通の文字コードを表す。
fn code_page(number: u32) -> u32 {
    if number <= 3 { SHIFT_JIS } else { number }
}

fn decode(page: u32, bytes: &[u8]) -> Vec<u16> {
    match code_page(page) {
        UTF8 => String::from_utf8_lossy(bytes).encode_utf16().collect(),
        SHIFT_JIS => text::decode_shift_jis(bytes),
        _ => bytes.iter().map(|byte| u16::from(*byte)).collect(),
    }
}

fn encode(page: u32, units: &[u16]) -> Vec<u8> {
    match code_page(page) {
        UTF8 => String::from_utf16_lossy(units).into_bytes(),
        SHIFT_JIS => text::encode_shift_jis(units),
        _ => units
            .iter()
            .map(|unit| u8::try_from(*unit).unwrap_or(b'?'))
            .collect(),
    }
}

/// 長さが負なら、0 で終わる文字列とし、その 0 も含める。
fn read_wide(address: u32, length: i32) -> Vec<u16> {
    with(|runtime| {
        let memory = runtime.memory();
        match u32::try_from(length) {
            Ok(length) => {
                let bytes = memory.slice(address, length * 2).unwrap_or_default();
                bytes
                    .as_chunks()
                    .0
                    .iter()
                    .map(|unit| u16::from_le_bytes(*unit))
                    .collect()
            }
            Err(_) => [memory.wide_text(address), vec![0]].concat(),
        }
    })
}

fn read_narrow(address: u32, length: i32) -> Vec<u8> {
    with(|runtime| {
        let memory = runtime.memory();
        match u32::try_from(length) {
            Ok(length) => memory.slice(address, length).unwrap_or_default().to_vec(),
            Err(_) => [memory.narrow_text(address), vec![0]].concat(),
        }
    })
}

/// 容量が 0 なら、要る長さだけを返す。`unit_size` は 1 文字のバイト数。
fn answer(address: u32, capacity: i32, bytes: &[u8], unit_size: usize) -> Result<u64> {
    let count = bytes.len() / unit_size;
    if capacity == 0 {
        return Ok(count as u64);
    }
    if count > capacity as usize {
        return fail(TOO_SMALL, 0);
    }
    with(|runtime| runtime.memory().write_all(address, bytes));
    Ok(count as u64)
}

fn to_bytes(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

fn is_valid_page(arguments: &mut Arguments) -> Result<u64> {
    Ok(matches!(code_page(arguments.long()), SHIFT_JIS | UTF8 | 1252 | 437 | 20127).into())
}

/// 文字の種類。`iswctype` などの表を作るのに使われる。
fn character_type(kind: u32, unit: u16) -> u16 {
    const UPPER: u16 = 1;
    const LOWER: u16 = 2;
    const DIGIT: u16 = 4;
    const SPACE: u16 = 8;
    const PUNCTUATION: u16 = 0x10;
    const CONTROL: u16 = 0x20;
    const BLANK: u16 = 0x40;
    const HEXADECIMAL: u16 = 0x80;
    const LETTER: u16 = 0x100;
    const DEFINED: u16 = 0x200;
    let Some(character) = char::from_u32(unit.into()).filter(|_| kind == 1) else {
        return 0;
    };
    let rules = [
        (character.is_uppercase(), UPPER),
        (character.is_lowercase(), LOWER),
        (character.is_ascii_digit(), DIGIT),
        (character.is_whitespace(), SPACE),
        (character.is_ascii_punctuation(), PUNCTUATION),
        (character.is_control(), CONTROL),
        (matches!(character, ' ' | '\t' | '\u{3000}'), BLANK),
        (character.is_ascii_hexdigit(), HEXADECIMAL),
        (character.is_alphabetic(), LETTER),
    ];
    let kinds = rules.into_iter().filter(|(holds, _)| *holds);
    kinds.fold(DEFINED, |kinds, (_, kind)| kinds | kind)
}

fn write_types(kind: u32, units: &[u16], target: u32) -> Result<u64> {
    let types: Vec<u16> = units.iter().map(|unit| character_type(kind, *unit)).collect();
    with(|runtime| runtime.memory().write_all(target, &to_bytes(&types)));
    Ok(TRUE)
}

/// 大文字と小文字をそろえる。そのほかの変換は、文字を変えない。
fn map_case(flags: u32, units: &[u16]) -> Vec<u16> {
    const LOWER: u32 = 0x100;
    const UPPER: u32 = 0x200;
    let change = |unit: u16| {
        let Some(character) = char::from_u32(unit.into()) else {
            return unit;
        };
        let changed = match flags & (LOWER | UPPER) {
            LOWER => character.to_lowercase().next(),
            UPPER => character.to_uppercase().next(),
            _ => None,
        };
        changed
            .and_then(|changed| u16::try_from(u32::from(changed)).ok())
            .unwrap_or(unit)
    };
    units.iter().map(|unit| change(*unit)).collect()
}

fn map_wide(arguments: &mut Arguments) -> Result<u64> {
    let (flags, source, length) = (arguments.long(), arguments.long(), arguments.int());
    let (target, capacity) = (arguments.long(), arguments.int());
    answer(
        target,
        capacity,
        &to_bytes(&map_case(flags, &read_wide(source, length))),
        2,
    )
}

fn compare_wide(arguments: &mut Arguments) -> Result<u64> {
    let (flags, first, first_length) = (arguments.long(), arguments.long(), arguments.int());
    let (second, second_length) = (arguments.long(), arguments.int());
    const IGNORE_CASE: u32 = 1;
    let read = |address, length| {
        let mut units = read_wide(address, length);
        if length < 0 {
            units.pop();
        }
        if flags & IGNORE_CASE != 0 {
            map_case(0x100, &units)
        } else {
            units
        }
    };
    let order = read(first, first_length).cmp(&read(second, second_length));
    Ok((order as i8 + 2) as u64)
}

/// 国や地域の情報。文字コードの番号だけを答える。
fn locale_information(kind: u32) -> &'static str {
    const NUMERIC: u32 = 0x2000_0000;
    match kind & 0xffff {
        0x1004 if kind & NUMERIC == 0 => "932",
        0x0b if kind & NUMERIC == 0 => "932",
        0x01 => "0411",
        0x59 => "ja",
        0x5a => "JP",
        _ => "",
    }
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("GetACP", |_| Ok(SHIFT_JIS.into())),
    ("GetOEMCP", |_| Ok(SHIFT_JIS.into())),
    ("GetConsoleCP", |_| Ok(SHIFT_JIS.into())),
    ("GetConsoleOutputCP", |_| Ok(SHIFT_JIS.into())),
    ("AreFileApisANSI", |_| Ok(TRUE)),
    ("IsValidCodePage", is_valid_page),
    ("GetCPInfo", |a| {
        let (page, target) = (code_page(a.long()), a.long());
        let (size, leads): (u32, &[u8]) = match page {
            SHIFT_JIS => (2, &[0x81, 0x9f, 0xe0, 0xfc]),
            UTF8 => (4, &[]),
            _ => (1, &[]),
        };
        with(|runtime| {
            runtime.memory().write(target, [0; 18]);
            runtime.memory().set_long(target, size);
            runtime.memory().write(target + 4, [b'?', 0]);
            runtime.memory().write_all(target + 6, leads);
        });
        Ok(TRUE)
    }),
    ("IsDBCSLeadByte", |a| {
        Ok(matches!(a.long() as u8, 0x81..=0x9f | 0xe0..=0xfc).into())
    }),
    ("MultiByteToWideChar", |a| {
        let (page, _, source, length) = (a.long(), a.long(), a.long(), a.int());
        let (target, capacity) = (a.long(), a.int());
        answer(
            target,
            capacity,
            &to_bytes(&decode(page, &read_narrow(source, length))),
            2,
        )
    }),
    ("WideCharToMultiByte", |a| {
        let (page, _, source, length) = (a.long(), a.long(), a.long(), a.int());
        let (target, capacity, _, was_replaced) = (a.long(), a.int(), a.long(), a.long());
        if was_replaced != 0 {
            with(|runtime| runtime.memory().set_long(was_replaced, 0));
        }
        answer(target, capacity, &encode(page, &read_wide(source, length)), 1)
    }),
    ("GetStringTypeW", |a| {
        let (kind, source, length, target) = (a.long(), a.long(), a.int(), a.long());
        write_types(kind, &read_wide(source, length), target)
    }),
    ("GetStringTypeA", |a| {
        let (_, kind, source, length, target) = (a.long(), a.long(), a.long(), a.int(), a.long());
        let bytes = read_narrow(source, length);
        let units: Vec<u16> = bytes.iter().map(|byte| u16::from(*byte)).collect();
        write_types(kind, &units, target)
    }),
    ("GetStringTypeExA", |a| {
        let (_, kind, source, length, target) = (a.long(), a.long(), a.long(), a.int(), a.long());
        let bytes = read_narrow(source, length);
        let units: Vec<u16> = bytes.iter().map(|byte| u16::from(*byte)).collect();
        write_types(kind, &units, target)
    }),
    ("LCMapStringW", |a| {
        a.long();
        map_wide(a)
    }),
    ("LCMapStringEx", |a| {
        a.long();
        let result = map_wide(a);
        let _ = (a.long(), a.long(), a.long());
        result
    }),
    ("LCMapStringA", |a| {
        let (_, flags, source, length) = (a.long(), a.long(), a.long(), a.int());
        let (target, capacity) = (a.long(), a.int());
        let units = map_case(flags, &decode(SHIFT_JIS, &read_narrow(source, length)));
        answer(target, capacity, &encode(SHIFT_JIS, &units), 1)
    }),
    ("CompareStringW", |a| {
        a.long();
        compare_wide(a)
    }),
    ("GetLocaleInfoA", |a| {
        let (_, kind, target, capacity) = (a.long(), a.long(), a.long(), a.int());
        let content = locale_information(kind);
        if content.is_empty() {
            return Ok(0);
        }
        answer(target, capacity, &[content.as_bytes(), &[0]].concat(), 1)
    }),
    ("GetLocaleInfoW", |a| {
        let (_, kind, target, capacity) = (a.long(), a.long(), a.long(), a.int());
        let content = locale_information(kind);
        if content.is_empty() {
            return Ok(0);
        }
        let units: Vec<u16> = content.encode_utf16().chain([0]).collect();
        answer(target, capacity, &to_bytes(&units), 2)
    }),
    ("IsValidLocale", |a| {
        let _ = (a.long(), a.long());
        Ok(TRUE)
    }),
    ("GetUserDefaultLCID", |_| Ok(JAPANESE)),
    ("GetSystemDefaultLCID", |_| Ok(JAPANESE)),
    ("GetThreadLocale", |_| Ok(JAPANESE)),
    ("GetUserDefaultLangID", |_| Ok(JAPANESE)),
    ("GetSystemDefaultLangID", |_| Ok(JAPANESE)),
    ("GetUserDefaultUILanguage", |_| Ok(JAPANESE)),
    ("GetSystemDefaultUILanguage", |_| Ok(JAPANESE)),
    ("lstrlenW", |a| {
        let address = a.long();
        Ok(with(|runtime| runtime.memory().wide_text(address).len()) as u64)
    }),
    ("lstrlenA", |a| {
        let address = a.long();
        Ok(with(|runtime| runtime.memory().narrow_text(address).len()) as u64)
    }),
];
