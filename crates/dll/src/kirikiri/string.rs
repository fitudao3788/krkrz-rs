//! `tTJSString` と `tTJSVariantString`、文字列を扱う関数。

use std::cmp::Ordering;

use krkrz_core::text::encode_shift_jis;
use krkrz_tjs2::{Result, Str, Value, format_string, to_expression};

use super::{
    value::{self, assign_text, load, load_list, narrow, text, wide, write_text},
    variant::{allocate, deallocate, place},
};
use crate::runtime::{Arguments, HostFunction, return_real, with};

fn field(address: u32) -> u32 {
    with(|runtime| runtime.memory().long(address))
}

fn initialize(this: u32, content: &Str) -> Result<u64> {
    write_text(this, content.units());
    Ok(this.into())
}

fn set(this: u32, content: &Str) -> Result<u64> {
    assign_text(this, content.units());
    Ok(this.into())
}

fn append(this: u32, units: &[u16]) -> Result<u64> {
    let whole = [text(this).units(), units].concat();
    assign_text(this, &whole);
    Ok(this.into())
}

fn concatenated(target: u32, left: &Str, right: &Str) -> Result<u64> {
    initialize(target, &left.concat(right))
}

/// 新しい `tTJSVariantString`。
fn new_string(units: &[u16]) -> Result<u64> {
    Ok(with(|runtime| runtime.create_string(units)).into())
}

fn new_text(content: &str) -> Result<u64> {
    new_string(&content.encode_utf16().collect::<Vec<_>>())
}

/// 先頭から `length` 文字まで。負なら、すべて。
fn shortened(content: &Str, length: i32) -> Str {
    let length = usize::try_from(length).unwrap_or(usize::MAX);
    Str::from_units(&content.units()[..content.len().min(length)])
}

/// 書き換えても、同じ文字列を持つほかのものに影響しないようにする。
fn separate(this: u32) -> u32 {
    with(|runtime| {
        let string = runtime.memory().long(this);
        if !runtime.string_is_shared(string) {
            return string;
        }
        let units = runtime.string_units(string);
        let new = runtime.create_string(&units);
        runtime.memory().set_long(this, new);
        runtime.release_string(string);
        new
    })
}

fn text_address(string: u32) -> u64 {
    with(|runtime| runtime.text_address(string)).into()
}

fn length(this: u32) -> Result<u64> {
    let string = field(this);
    Ok(with(|runtime| runtime.string_length(string)).into())
}

fn lower(units: &[u16]) -> Vec<u16> {
    let change = |unit: &u16| {
        if (0x41..=0x5a).contains(unit) {
            unit + 0x20
        } else {
            *unit
        }
    };
    units.iter().map(change).collect()
}

fn upper(units: &[u16]) -> Vec<u16> {
    let change = |unit: &u16| {
        if (0x61..=0x7a).contains(unit) {
            unit - 0x20
        } else {
            *unit
        }
    };
    units.iter().map(change).collect()
}

fn order_number(order: Ordering) -> Result<u64> {
    Ok(u64::from(order as i32 as u32))
}

fn compare_ignoring_case(left: &Str, right: &Str) -> Result<u64> {
    order_number(lower(left.units()).cmp(&lower(right.units())))
}

fn replace(content: &[u16], from: &[u16], to: &[u16], is_all: bool) -> Vec<u16> {
    if from.is_empty() {
        return content.to_vec();
    }
    let mut result = Vec::with_capacity(content.len());
    let mut rest = content;
    let mut can_replace = true;
    while !rest.is_empty() {
        if can_replace && rest.starts_with(from) {
            result.extend_from_slice(to);
            rest = &rest[from.len()..];
            can_replace = is_all;
        } else {
            result.push(rest[0]);
            rest = &rest[1..];
        }
    }
    result
}

fn write_wide(address: u32, units: &[u16]) -> Result<u64> {
    let bytes: Vec<u8> = units
        .iter()
        .chain(&[0])
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    with(|runtime| runtime.memory().write_all(address, &bytes));
    Ok(address.into())
}

fn write_number(address: u32, value: i64) -> Result<u64> {
    write_wide(address, &value.to_string().encode_utf16().collect::<Vec<_>>())
}

fn escaped(value: &Value) -> Result<Str> {
    let expression = to_expression(value, "")?;
    // 前後の引用符を除く。
    Ok(Str::from_units(
        expression.get(1..expression.len() - 1).unwrap_or_default(),
    ))
}

/// `tTJSVariantString` の中身を `change` で直す。
fn rewrite(string: u32, change: impl FnOnce(&mut Vec<u16>)) -> Result<u64> {
    with(|runtime| {
        let mut units = runtime.string_units(string);
        change(&mut units);
        runtime.set_string_units(string, &units);
    });
    Ok(0)
}

/// 後ろに `units` を足した `tTJSVariantString`。元がなければ、新しく作る。
fn appended(string: u32, units: &[u16]) -> Result<u64> {
    if string == 0 {
        return new_string(units);
    }
    rewrite(string, |content| content.extend_from_slice(units))?;
    Ok(string.into())
}

/// C と同じ書き方の `\` の並びを、文字に直す。
fn unescaped(units: &[u16]) -> Vec<u16> {
    let mut result = Vec::with_capacity(units.len());
    let mut rest = units.iter().copied().peekable();
    let hex = |unit: u16| char::from_u32(unit.into()).and_then(|letter| letter.to_digit(16));
    while let Some(unit) = rest.next() {
        if unit != u16::from(b'\\') {
            result.push(unit);
            continue;
        }
        let Some(next) = rest.next() else { break };
        result.push(match u8::try_from(next).unwrap_or(0) {
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'n' => 10,
            b'r' => 13,
            b't' => 9,
            b'v' => 11,
            b'0' => 0,
            b'x' | b'X' => {
                let mut value = 0;
                for _ in 0..4 {
                    let Some(digit) = rest.peek().and_then(|unit| hex(*unit)) else {
                        break;
                    };
                    value = value * 16 + digit as u16;
                    rest.next();
                }
                value
            }
            _ => next,
        });
    }
    result
}

/// 書き換えられない文字列の場所。同じ内容には、同じ場所を返す。
pub fn constant_text(content: &str) -> u32 {
    with(|runtime| {
        let key = format!("定数の文字列 {content}");
        runtime.find_function(&key).unwrap_or_else(|| {
            let units = content.encode_utf16().chain([0]);
            let bytes: Vec<u8> = units.flat_map(u16::to_le_bytes).collect();
            let address = runtime.allocate(bytes.len() as u32);
            runtime.memory().write_all(address, &bytes);
            runtime.set_named_address(&key, address);
            address
        })
    })
}

fn variant_string(arguments: &mut Arguments) -> Str {
    let string = arguments.long();
    Str::from_units(with(|runtime| runtime.string_units(string)))
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("tTJSString::tTJSString()", |a| {
        initialize(a.long(), &Str::empty())
    }),
    ("tTJSString::tTJSString(const tTJSString &)", |a| {
        let (this, other) = (a.long(), field(a.long()));
        with(|runtime| {
            runtime.add_string_reference(other);
            runtime.memory().set_long(this, other);
        });
        Ok(this.into())
    }),
    ("tTJSString::tTJSString(tTJSVariantString *)", |a| {
        let (this, string) = (a.long(), a.long());
        with(|runtime| {
            runtime.add_string_reference(string);
            runtime.memory().set_long(this, string);
        });
        Ok(this.into())
    }),
    ("tTJSString::tTJSString(const tjs_char *)", |a| {
        initialize(a.long(), &wide(a.long()))
    }),
    ("tTJSString::tTJSString(const tjs_nchar *)", |a| {
        initialize(a.long(), &narrow(a.long()))
    }),
    ("tTJSString::tTJSString(const tTJSStringBufferLength)", |a| {
        let (this, length) = (a.long(), a.long());
        with(|runtime| {
            let string = runtime.create_buffer(length);
            runtime.memory().set_long(this, string);
        });
        Ok(this.into())
    }),
    ("tTJSString::tTJSString(tjs_char)", |a| {
        let (this, unit) = (a.long(), a.long() as u16);
        initialize(this, &Str::from_units([unit]))
    }),
    ("tTJSString::tTJSString(const tTJSVariant &)", |a| {
        let (this, value) = (a.long(), load(a.long()));
        initialize(this, &value.string()?)
    }),
    ("tTJSString::tTJSString(const tTJSString &,int)", |a| {
        let (this, other, length) = (a.long(), text(a.long()), a.int());
        initialize(this, &shortened(&other, length))
    }),
    ("tTJSString::tTJSString(const tjs_char *,int)", |a| {
        let (this, other, length) = (a.long(), a.long(), a.int());
        // 終わりの 0 がないこともあるので、指定された長さの中だけを見る。
        let units: Vec<u16> = with(|runtime| {
            let bytes = runtime
                .memory()
                .slice(other, length.max(0) as u32 * 2)
                .unwrap_or_default();
            let units = bytes.as_chunks().0.iter().map(|unit| u16::from_le_bytes(*unit));
            units.take_while(|unit| *unit != 0).collect()
        });
        initialize(
            this,
            &if length < 0 {
                wide(other)
            } else {
                Str::from_units(units)
            },
        )
    }),
    ("tTJSString::tTJSString(tjs_int)", |a| {
        let (this, number) = (a.long(), a.int());
        initialize(this, &number.to_string().into())
    }),
    ("tTJSString::~ tTJSString()", |a| {
        let string = field(a.long());
        with(|runtime| runtime.release_string(string));
        Ok(0)
    }),
    ("tTJSString & tTJSString::operator =(const tTJSString &)", |a| {
        let (this, other) = (a.long(), field(a.long()));
        with(|runtime| {
            runtime.add_string_reference(other);
            let old = runtime.memory().long(this);
            runtime.memory().set_long(this, other);
            runtime.release_string(old);
        });
        Ok(this.into())
    }),
    ("tTJSString & tTJSString::operator =(const tjs_char *)", |a| {
        set(a.long(), &wide(a.long()))
    }),
    ("tTJSString & tTJSString::operator =(const tjs_nchar *)", |a| {
        set(a.long(), &narrow(a.long()))
    }),
    ("void tTJSString::operator +=(const tTJSString &)", |a| {
        append(a.long(), text(a.long()).units())
    }),
    ("void tTJSString::operator +=(const tTJSVariantString *)", |a| {
        let this = a.long();
        append(this, variant_string(a).units())
    }),
    ("void tTJSString::operator +=(const tjs_char *)", |a| {
        append(a.long(), wide(a.long()).units())
    }),
    ("void tTJSString::operator +=(tjs_char)", |a| {
        append(a.long(), &[a.long() as u16])
    }),
    ("void tTJSString::Clear()", |a| set(a.long(), &Str::empty())),
    ("tjs_char * tTJSString::AllocBuffer(tjs_uint)", |a| {
        let (this, length) = (a.long(), a.long());
        let string = with(|runtime| {
            let old = runtime.memory().long(this);
            let string = runtime.create_buffer(length);
            runtime.memory().set_long(this, string);
            runtime.release_string(old);
            string
        });
        Ok(text_address(string))
    }),
    ("tjs_char * tTJSString::AppendBuffer(tjs_uint)", |a| {
        let (this, added) = (a.long(), a.long());
        let mut units = text(this).units().to_vec();
        units.resize(units.len() + added as usize, 0);
        assign_text(this, &units);
        Ok(text_address(field(this)))
    }),
    ("void tTJSString::FixLen()", |a| {
        let this = a.long();
        let units = wide(text_address(field(this)) as u32);
        set(this, &units)
    }),
    (
        "void tTJSString::Replace(const tTJSString &,const tTJSString &,bool)",
        |a| {
            let (this, from, to, is_all) = (a.long(), text(a.long()), text(a.long()), a.flag());
            assign_text(
                this,
                &replace(text(this).units(), from.units(), to.units(), is_all),
            );
            Ok(0)
        },
    ),
    ("void tTJSString::ToLowerCase()", |a| {
        let this = a.long();
        assign_text(this, &lower(text(this).units()));
        Ok(0)
    }),
    // 名前の綴りは、原作のまま。
    ("void tTJSString::ToUppserCase()", |a| {
        let this = a.long();
        assign_text(this, &upper(text(this).units()));
        Ok(0)
    }),
    ("tjs_uint32 * tTJSString::GetHint()", |a| {
        let string = field(a.long());
        Ok(with(|runtime| runtime.hint_address(string)).into())
    }),
    ("tjs_char * tTJSString::Independ()", |a| {
        Ok(text_address(separate(a.long())))
    }),
    ("const tjs_char * tTJSString::c_str() const", |a| {
        Ok(text_address(field(a.long())))
    }),
    (
        "tTJSVariantString * tTJSString::AsVariantStringNoAddRef() const",
        |a| Ok(field(a.long()).into()),
    ),
    ("tjs_int64 tTJSString::AsInteger() const", |a| {
        Ok(Value::from(text(a.long())).int()? as u64)
    }),
    ("bool tTJSString::operator ==(const tTJSString &) const", |a| {
        Ok((text(a.long()) == text(a.long())).into())
    }),
    ("bool tTJSString::operator !=(const tTJSString &) const", |a| {
        Ok((text(a.long()) != text(a.long())).into())
    }),
    ("tjs_int tTJSString::CompareIC(const tTJSString &) const", |a| {
        compare_ignoring_case(&text(a.long()), &text(a.long()))
    }),
    ("bool tTJSString::operator ==(const tjs_char *) const", |a| {
        Ok((text(a.long()) == wide(a.long())).into())
    }),
    ("bool tTJSString::operator !=(const tjs_char *) const", |a| {
        Ok((text(a.long()) != wide(a.long())).into())
    }),
    ("tjs_int tTJSString::CompareIC(const tjs_char *) const", |a| {
        compare_ignoring_case(&text(a.long()), &wide(a.long()))
    }),
    ("bool tTJSString::operator <(const tTJSString &) const", |a| {
        Ok((text(a.long()) < text(a.long())).into())
    }),
    ("bool tTJSString::operator >(const tTJSString &) const", |a| {
        Ok((text(a.long()) > text(a.long())).into())
    }),
    (
        "tTJSString tTJSString::operator +(const tTJSString &) const",
        |a| concatenated(a.long(), &text(a.long()), &text(a.long())),
    ),
    ("tTJSString tTJSString::operator +(const tjs_char *) const", |a| {
        concatenated(a.long(), &text(a.long()), &wide(a.long()))
    }),
    ("tTJSString tTJSString::operator +(tjs_char) const", |a| {
        concatenated(a.long(), &text(a.long()), &Str::from_units([a.long() as u16]))
    }),
    (
        "tTJSString ::operator +(const tjs_char *,const tTJSString &)",
        |a| concatenated(a.long(), &wide(a.long()), &text(a.long())),
    ),
    ("tjs_char tTJSString::operator [](tjs_uint) const", |a| {
        let (this, index) = (text(a.long()), a.long());
        Ok(this.units().get(index as usize).copied().unwrap_or(0).into())
    }),
    ("void tTJSString::AsLowerCase(tTJSString &) const", |a| {
        let this = text(a.long());
        set(a.long(), &Str::from_units(lower(this.units())))
    }),
    ("void tTJSString::AsUpperCase(tTJSString &) const", |a| {
        let this = text(a.long());
        set(a.long(), &Str::from_units(upper(this.units())))
    }),
    ("void tTJSString::EscapeC(tTJSString &) const", |a| {
        let this = Value::from(text(a.long()));
        set(a.long(), &escaped(&this)?)
    }),
    ("bool tTJSString::StartsWith(const tjs_char *) const", |a| {
        Ok(text(a.long()).units().starts_with(wide(a.long()).units()).into())
    }),
    ("bool tTJSString::StartsWith(const tTJSString &) const", |a| {
        Ok(text(a.long()).units().starts_with(text(a.long()).units()).into())
    }),
    ("tjs_int tTJSString::GetNarrowStrLen() const", |a| {
        Ok(encode_shift_jis(text(a.long()).units()).len() as u64)
    }),
    ("void tTJSString::ToNarrowStr(tjs_nchar *,tjs_int) const", |a| {
        let (this, target, capacity) = (text(a.long()), a.long(), a.int());
        let mut bytes = encode_shift_jis(this.units());
        bytes.truncate(capacity.max(0) as usize);
        bytes.push(0);
        with(|runtime| runtime.memory().write_all(target, &bytes));
        Ok(0)
    }),
    ("bool tTJSString::IsEmpty() const", |a| {
        Ok((field(a.long()) == 0).into())
    }),
    ("tjs_int tTJSString::GetLen() const", |a| length(a.long())),
    ("tjs_int tTJSString::length() const", |a| length(a.long())),
    ("tjs_char tTJSString::GetLastChar() const", |a| {
        Ok(text(a.long()).units().last().copied().unwrap_or(0).into())
    }),
    ("void * tTJSString::operator new(size_t)", allocate),
    ("void tTJSString::operator delete(void *)", deallocate),
    ("void * tTJSString::operator new [](size_t)", allocate),
    ("void tTJSString::operator delete [](void *)", deallocate),
    ("void * tTJSString::operator new(size_t,void *)", place),
    // tTJSVariantString
    ("void tTJSVariantString::AddRef()", |a| {
        let string = a.long();
        with(|runtime| runtime.add_string_reference(string));
        Ok(0)
    }),
    ("void tTJSVariantString::Release()", |a| {
        let string = a.long();
        with(|runtime| runtime.release_string(string));
        Ok(0)
    }),
    ("tTJSVariantString::operator const tjs_char *() const", |a| {
        // 空の文字列は、0 で返す決まり。
        let string = a.long();
        Ok(if string == 0 { 0 } else { text_address(string) })
    }),
    ("tjs_int tTJSVariantString::GetLength() const", |a| {
        let string = a.long();
        Ok(with(|runtime| runtime.string_length(string)).into())
    }),
    ("tjs_uint32 * tTJSVariantString::GetHint()", |a| {
        let string = a.long();
        Ok(with(|runtime| runtime.hint_address(string)).into())
    }),
    ("tTJSVariantString * tTJSVariantString::FixLength()", |a| {
        let string = a.long();
        with(|runtime| runtime.fix_length(string));
        Ok(string.into())
    }),
    ("tTVInteger tTJSVariantString::ToInteger() const", |a| {
        Ok(Value::from(variant_string(a)).int()? as u64)
    }),
    ("tTVReal tTJSVariantString::ToReal() const", |a| {
        return_real(Value::from(variant_string(a)).real()?)
    }),
    ("void tTJSVariantString::ToNumber(tTJSVariant &) const", |a| {
        let number = Value::from(variant_string(a)).number()?;
        value::assign(a.long(), &number);
        Ok(0)
    }),
    ("tjs_int tTJSVariantString::GetRefCount() const", |a| {
        Ok(u64::from(field(a.long())) + 1)
    }),
    // そのほかの関数
    ("tjs_int ::TJS_atoi(const tjs_char *)", |a| {
        Ok(Value::from(wide(a.long())).int()? as u64)
    }),
    ("tjs_char * ::TJS_int_to_str(tjs_int,tjs_char *)", |a| {
        let (number, target) = (a.int(), a.long());
        write_number(target, number.into())
    }),
    ("tjs_char * ::TJS_tTVInt_to_str(tjs_int64,tjs_char *)", |a| {
        let (number, target) = (a.quad(), a.long());
        write_number(target, number as i64)
    }),
    (
        "tjs_int ::TJS_strnicmp(const tjs_char *,const tjs_char *,size_t)",
        |a| {
            let (left, right, length) = (wide(a.long()), wide(a.long()), a.int());
            compare_ignoring_case(&shortened(&left, length), &shortened(&right, length))
        },
    ),
    ("tjs_int ::TJS_stricmp(const tjs_char *,const tjs_char *)", |a| {
        compare_ignoring_case(&wide(a.long()), &wide(a.long()))
    }),
    (
        "void ::TJS_strcpy_maxlen(tjs_char *,const tjs_char *,size_t)",
        |a| {
            let (target, source, length) = (a.long(), wide(a.long()), a.int());
            write_wide(target, shortened(&source, length).units())
        },
    ),
    ("void ::TJS_strcpy(tjs_char *,const tjs_char *)", |a| {
        let (target, source) = (a.long(), wide(a.long()));
        write_wide(target, source.units())
    }),
    ("size_t ::TJS_strlen(const tjs_char *)", |a| {
        Ok(wide(a.long()).len() as u64)
    }),
    (
        "tTJSVariantString * ::TJSAllocVariantString(const tjs_char *,const tjs_char *)",
        |a| new_string(wide(a.long()).concat(&wide(a.long())).units()),
    ),
    (
        "tTJSVariantString * ::TJSAllocVariantString(const tjs_char *,tjs_int)",
        |a| new_string(shortened(&wide(a.long()), a.int()).units()),
    ),
    (
        "tTJSVariantString * ::TJSAllocVariantString(const tjs_char *)",
        |a| new_string(wide(a.long()).units()),
    ),
    (
        "tTJSVariantString * ::TJSAllocVariantString(const tjs_nchar *)",
        |a| new_string(narrow(a.long()).units()),
    ),
    (
        "tTJSVariantString * ::TJSAllocVariantStringBuffer(tjs_uint)",
        |a| {
            let length = a.long();
            Ok(with(|runtime| runtime.create_buffer(length)).into())
        },
    ),
    (
        "tTJSVariantString * ::TJSFormatString(const tjs_char *,tjs_uint,tTJSVariant * *)",
        |a| {
            let (format, count, list) = (wide(a.long()), a.int(), a.long());
            new_string(format_string(&format, &load_list(count, list))?.units())
        },
    ),
    ("tTJSVariantString * ::TJSIntegerToString(tjs_int64)", |a| {
        new_text(&(a.quad() as i64).to_string())
    }),
    ("tTJSVariantString * ::TJSRealToString(tjs_real)", |a| {
        new_string(Value::from(a.real()).string()?.units())
    }),
    ("tTJSVariantString * ::TJSRealToHexString(tjs_real)", |a| {
        new_string(&to_expression(&a.real().into(), "")?)
    }),
    ("tTVInteger ::TJSStringToInteger(const tjs_char *)", |a| {
        Ok(Value::from(wide(a.long())).int()? as u64)
    }),
    ("tTVReal ::TJSStringToReal(const tjs_char *)", |a| {
        return_real(Value::from(wide(a.long())).real()?)
    }),
    ("tTJSString ::TJSInt32ToHex(tjs_uint32,int)", |a| {
        let (target, number, width) = (a.long(), a.long(), a.int().max(0) as usize);
        initialize(target, &format!("{number:0width$X}").into())
    }),
    (
        "tTJSString ::TJSVariantToReadableString(const tTJSVariant &,tjs_int)",
        |a| {
            let (target, value, limit) = (a.long(), load(a.long()), a.int().max(0) as usize);
            let shown: String = value.to_display().chars().take(limit).collect();
            initialize(target, &format!("({}){shown}", value.type_name()).into())
        },
    ),
    (
        "tTJSString ::TJSVariantToExpressionString(const tTJSVariant &)",
        |a| {
            let (target, value) = (a.long(), load(a.long()));
            initialize(target, &Str::from_units(to_expression(&value, "")?))
        },
    ),
    (
        "tjs_int ::TVPWideCharToUtf8String(const tjs_char *,char *)",
        |a| {
            let (source, target) = (wide(a.long()), a.long());
            let bytes = source.to_string().into_bytes();
            if target != 0 {
                with(|runtime| runtime.memory().write_all(target, &bytes));
            }
            Ok(bytes.len() as u64)
        },
    ),
    (
        "tjs_int ::TVPUtf8ToWideCharString(const char *,tjs_char *)",
        |a| {
            let (source, target) = (a.long(), a.long());
            let bytes = with(|runtime| runtime.memory().narrow_text(source));
            let Ok(content) = String::from_utf8(bytes) else {
                const INVALID: u64 = 0xffff_ffff;
                return Ok(INVALID);
            };
            let units: Vec<u16> = content.encode_utf16().collect();
            if target != 0 {
                let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
                with(|runtime| runtime.memory().write_all(target, &bytes));
            }
            Ok(units.len() as u64)
        },
    ),
    (
        "void tTJSVariantString::SetString(const tjs_char *,tjs_int)",
        |a| {
            let (string, source, length) = (a.long(), wide(a.long()), a.int());
            let units = shortened(&source, length);
            rewrite(string, |content| *content = units.units().to_vec())
        },
    ),
    ("void tTJSVariantString::SetString(const tjs_nchar *)", |a| {
        let (string, source) = (a.long(), narrow(a.long()));
        rewrite(string, |content| *content = source.units().to_vec())
    }),
    ("void tTJSVariantString::ResetString(const tjs_char *)", |a| {
        let (string, source) = (a.long(), wide(a.long()));
        rewrite(string, |content| *content = source.units().to_vec())
    }),
    ("void tTJSVariantString::AllocBuffer(tjs_uint)", |a| {
        let (string, length) = (a.long(), a.long() as usize);
        rewrite(string, |content| *content = vec![0; length])
    }),
    ("void tTJSVariantString::AppendBuffer(tjs_uint)", |a| {
        let (string, length) = (a.long(), a.long() as usize);
        rewrite(string, |content| content.resize(content.len() + length, 0))
    }),
    ("void tTJSVariantString::Append(const tjs_char *)", |a| {
        let (string, source) = (a.long(), wide(a.long()));
        appended(string, source.units())
    }),
    ("void tTJSVariantString::Append(const tjs_char *,tjs_int)", |a| {
        let (string, source, length) = (a.long(), wide(a.long()), a.int());
        appended(string, shortened(&source, length).units())
    }),
    (
        "tTJSVariantString * ::TJSAppendVariantString(tTJSVariantString *,const tjs_char *)",
        |a| {
            let (string, source) = (a.long(), a.long());
            if source == 0 {
                return Ok(string.into());
            }
            appended(string, wide(source).units())
        },
    ),
    (
        "tTJSVariantString * ::TJSAppendVariantString(tTJSVariantString *,const tTJSVariantString *)",
        |a| {
            let (string, source) = (a.long(), a.long());
            if source == 0 {
                return Ok(string.into());
            }
            let units = with(|runtime| runtime.string_units(source));
            appended(string, &units)
        },
    ),
    // 長さ、空けてある 4 バイト、文字の順に並んだものを読み、読んだ位置を進める。
    (
        "tTJSVariantString * ::TJSAllocVariantString(const tjs_uint8 * *)",
        |a| {
            let place = a.long();
            let source = field(place);
            let length = field(source);
            let skip = if length == 0 { 4 } else { 8 + length * 2 };
            let units = with(|runtime| {
                runtime.memory().set_long(place, source + skip);
                (0..length)
                    .map(|index| runtime.memory().word(source + 8 + index * 2))
                    .collect::<Vec<_>>()
            });
            new_string(&units)
        },
    ),
    ("tjs_char * ::TJSVS_malloc(tjs_uint)", |a| {
        let length = a.long();
        Ok(with(|runtime| runtime.allocate((length + 1) * 2)).into())
    }),
    ("tjs_char * ::TJSVS_realloc(tjs_char *,tjs_uint)", |a| {
        let (old, length) = (a.long(), a.long());
        Ok(with(|runtime| runtime.reallocate(old, (length + 1) * 2)).into())
    }),
    ("void ::TJSVS_free(tjs_char *)", deallocate),
    (
        "const tjs_char * ::TJSVariantTypeToTypeString(tTJSVariantType)",
        |a| {
            const NAMES: [&str; 6] = ["void", "object", "string", "octet", "int", "real"];
            let name = NAMES.get(a.long() as usize).copied().unwrap_or("unknown");
            Ok(constant_text(name).into())
        },
    ),
    ("tjs_uint32 ::TJSGetFPClass(tjs_real)", |a| {
        const NAN: u64 = 1;
        const INFINITY: u64 = 2;
        const NEGATIVE: u64 = 8;
        let value = a.real();
        let class = if value.is_nan() {
            NAN
        } else if value.is_infinite() {
            INFINITY
        } else {
            0
        };
        Ok(class | if value.is_sign_negative() { NEGATIVE } else { 0 })
    }),
    ("void tTJSString::UnescapeC(tTJSString &) const", |a| {
        let this = text(a.long());
        set(a.long(), &Str::from_units(unescaped(this.units())))
    }),
];
