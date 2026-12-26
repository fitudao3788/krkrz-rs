//! `tTJSVariant` と `tTJSVariantOctet` の関数。

use krkrz_tjs2::{Error, Result, Str, Value};

use super::{
    object, operate,
    value::{self, assign, clear, copy, create, load, narrow, wide},
};
use crate::runtime::{Arguments, HostFunction, return_real, with};

/// 対象の値を、もう 1 つの値との演算の結果に置き換える。
fn update<const CODE: u32>(arguments: &mut Arguments) -> Result<u64> {
    let (this, other) = (arguments.long(), load(arguments.long()));
    assign(this, &operate(CODE, &load(this), &other)?);
    Ok(this.into())
}

/// 演算の結果を、新しい値として返す。
fn combine<const CODE: u32>(arguments: &mut Arguments) -> Result<u64> {
    let (target, this, other) = (arguments.long(), load(arguments.long()), load(arguments.long()));
    create(target, &operate(CODE, &this, &other)?);
    Ok(target.into())
}

fn compare(arguments: &mut Arguments, holds: fn(&Value, &Value) -> Result<bool>) -> Result<u64> {
    let (target, this, other) = (arguments.long(), load(arguments.long()), load(arguments.long()));
    create(target, &holds(&this, &other)?.into());
    Ok(target.into())
}

fn test(arguments: &mut Arguments, holds: fn(&Value, &Value) -> Result<bool>) -> Result<u64> {
    let (this, other) = (load(arguments.long()), load(arguments.long()));
    Ok(holds(&this, &other)?.into())
}

fn is_less(left: &Value, right: &Value) -> Result<bool> {
    Ok(left.compare(right)?.is_some_and(|order| order.is_lt()))
}

fn is_greater(left: &Value, right: &Value) -> Result<bool> {
    is_less(right, left)
}

/// 対象の値を、`change` で置き換える。
fn change(arguments: &mut Arguments, change: fn(Value) -> Result<Value>) -> Result<u64> {
    let this = arguments.long();
    assign(this, &change(load(this))?);
    Ok(this.into())
}

fn make(arguments: &mut Arguments, change: fn(Value) -> Result<Value>) -> Result<u64> {
    let (target, this) = (arguments.long(), load(arguments.long()));
    create(target, &change(this)?);
    Ok(target.into())
}

fn invert_bits(value: Value) -> Result<Value> {
    Ok(Value::Integer(!value.int()?))
}

fn kind(arguments: &mut Arguments) -> Result<u64> {
    let this = arguments.long();
    Ok(with(|runtime| runtime.memory().long(this + 8)).into())
}

fn field(address: u32) -> u64 {
    with(|runtime| runtime.memory().long(address)).into()
}

/// オブジェクトの入った値でなければ、例外にする。
fn object_field(arguments: &mut Arguments, offset: u32) -> Result<u64> {
    let this = arguments.long();
    if !value::is_object(this) {
        // 変換できないことを知らせる例外を作らせる。
        load(this).object()?;
        return Err(Error::InvalidType);
    }
    Ok(field(this + offset))
}

fn new_object_field(arguments: &mut Arguments, offset: u32) -> Result<u64> {
    let address = object_field(arguments, offset)?;
    object::add_reference(address as u32);
    Ok(address)
}

/// `tTJSVariantClosure` は値の先頭にあるので、そのまま返す。
fn closure(arguments: &mut Arguments) -> Result<u64> {
    let this = arguments.long();
    if !value::is_object(this) {
        load(this).object()?;
    }
    Ok(this.into())
}

/// 文字列の入った値の、`tTJSVariantString`。
fn string_field(this: u32) -> Result<u32> {
    match load(this) {
        Value::Void => Ok(0),
        Value::String(_) => Ok(field(this) as u32),
        other => Err(Error::message(format!(
            "({}) から String へ型を変換できません",
            other.type_name()
        ))),
    }
}

fn octet_field(this: u32) -> Result<u32> {
    match load(this) {
        Value::Void => Ok(0),
        Value::Octet(_) => Ok(field(this) as u32),
        other => Err(Error::message(format!(
            "({}) から Octet へ型を変換できません",
            other.type_name()
        ))),
    }
}

fn integer(arguments: &mut Arguments) -> Result<u64> {
    Ok(load(arguments.long()).int()? as u64)
}

fn real(arguments: &mut Arguments) -> Result<u64> {
    return_real(load(arguments.long()).real()?)
}

fn copy_from(arguments: &mut Arguments) -> Result<u64> {
    let (this, other) = (arguments.long(), arguments.long());
    if this != other {
        // 置き換える前の値が、新しい値を持っていることがある。
        let scratch = with(|runtime| runtime.allocate(value::VALUE_SIZE));
        copy(this, scratch);
        clear(this);
        copy(other, this);
        clear(scratch);
        with(|runtime| runtime.release(scratch));
    }
    Ok(this.into())
}

fn set(this: u32, value: impl Into<Value>) -> Result<u64> {
    assign(this, &value.into());
    Ok(this.into())
}

fn initialize(this: u32, value: impl Into<Value>) -> Result<u64> {
    create(this, &value.into());
    Ok(this.into())
}

fn string_value(string: u32) -> Str {
    Str::from_units(with(|runtime| runtime.string_units(string)))
}

fn octet_value(octet: u32) -> Value {
    Value::Octet(with(|runtime| runtime.octet_bytes(octet)).into())
}

fn bytes(address: u32, length: u32) -> Vec<u8> {
    with(|runtime| {
        runtime
            .memory()
            .slice(address, length)
            .unwrap_or_default()
            .to_vec()
    })
}

/// `tTJSVariantOctet` の場所に、バイト列を持たせる。中の並びは、長さ、参照の数、中身。
fn fill_octet(octet: u32, content: &[u8]) {
    with(|runtime| {
        let data = runtime.allocate(content.len() as u32);
        runtime.memory().write_all(data, content);
        for (index, value) in (0..).zip([content.len() as u32, 1, data]) {
            runtime.memory().set_long(octet + index * 4, value);
        }
    });
}

/// 2 つの `tTJSVariantOctet` をつないだ中身。
fn joined(first: u32, second: u32) -> Vec<u8> {
    with(|runtime| [runtime.octet_bytes(first), runtime.octet_bytes(second)].concat())
}

fn create_octet(content: &[u8]) -> Result<u64> {
    Ok(with(|runtime| runtime.create_octet(content)).into())
}

fn objects(object: u32, this: u32) -> Value {
    Value::Object(object::find(object), object::find(this))
}

/// 保存された形の値と、その長さ。型を表す 1 バイトに、中身が続く。
fn persisted(start: u32) -> (Value, u32) {
    let [kind] = with(|runtime| runtime.memory().read::<1>(start));
    let body = start + 1;
    let length = || with(|runtime| runtime.memory().long(body));
    let number = || with(|runtime| u64::from_le_bytes(runtime.memory().read(body)));
    match kind {
        2 => {
            let count = length();
            let units: Vec<u16> = with(|runtime| {
                (0..count)
                    .map(|at| runtime.memory().word(body + 4 + at * 2))
                    .collect()
            });
            (Str::from_units(units).into(), 5 + count * 2)
        }
        3 => {
            let count = length();
            (Value::Octet(bytes(body + 4, count).into()), 5 + count)
        }
        4 => (Value::Integer(number() as i64), 9),
        5 => (Value::Real(f64::from_bits(number())), 9),
        _ => (Value::Void, 1),
    }
}

pub fn allocate(arguments: &mut Arguments) -> Result<u64> {
    let size = arguments.long();
    Ok(with(|runtime| runtime.allocate(size)).into())
}

pub fn deallocate(arguments: &mut Arguments) -> Result<u64> {
    let address = arguments.long();
    with(|runtime| runtime.release(address));
    Ok(0)
}

/// 場所を指定した `new`。
pub fn place(arguments: &mut Arguments) -> Result<u64> {
    let (_, address) = (arguments.long(), arguments.long());
    Ok(address.into())
}

fn new_octet(arguments: &mut Arguments) -> Result<u64> {
    let (address, length) = (arguments.long(), arguments.long());
    let bytes = bytes(address, length);
    Ok(with(|runtime| runtime.create_octet(&bytes)).into())
}

fn release_octet(arguments: &mut Arguments) -> Result<u64> {
    let octet = arguments.long();
    with(|runtime| runtime.release_octet(octet));
    Ok(0)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("tTJSVariant::tTJSVariant()", |a| {
        initialize(a.long(), Value::Void)
    }),
    ("tTJSVariant::tTJSVariant(const tTJSVariant &)", |a| {
        let (this, other) = (a.long(), a.long());
        copy(other, this);
        Ok(this.into())
    }),
    ("tTJSVariant::tTJSVariant(iTJSDispatch2 *)", |a| {
        let (this, object) = (a.long(), a.long());
        initialize(this, objects(object, 0))
    }),
    ("tTJSVariant::tTJSVariant(iTJSDispatch2 *,iTJSDispatch2 *)", |a| {
        let (this, object, owner) = (a.long(), a.long(), a.long());
        initialize(this, objects(object, owner))
    }),
    ("tTJSVariant::tTJSVariant(const tjs_char *)", |a| {
        let (this, text) = (a.long(), a.long());
        initialize(this, wide(text))
    }),
    ("tTJSVariant::tTJSVariant(const tTJSString &)", |a| {
        let (this, text) = (a.long(), a.long());
        initialize(this, value::text(text))
    }),
    ("tTJSVariant::tTJSVariant(const tjs_nchar *)", |a| {
        let (this, text) = (a.long(), a.long());
        initialize(this, narrow(text))
    }),
    ("tTJSVariant::tTJSVariant(const tjs_uint8 *,tjs_uint)", |a| {
        let (this, address, length) = (a.long(), a.long(), a.long());
        initialize(this, Value::Octet(bytes(address, length).into()))
    }),
    ("tTJSVariant::tTJSVariant(const tjs_uint8 * *)", |a| {
        let (this, source) = (a.long(), a.long());
        // 原作は読む位置を進め損ねるので、意図されている形式で読む。
        let start = with(|runtime| runtime.memory().long(source));
        let (value, size) = persisted(start);
        with(|runtime| runtime.memory().set_long(source, start + size));
        initialize(this, value)
    }),
    ("tTJSVariant::tTJSVariant(bool)", |a| {
        initialize(a.long(), a.flag())
    }),
    ("tTJSVariant::tTJSVariant(tjs_int32)", |a| {
        initialize(a.long(), a.int())
    }),
    ("tTJSVariant::tTJSVariant(tjs_int64)", |a| {
        initialize(a.long(), a.quad() as i64)
    }),
    ("tTJSVariant::tTJSVariant(tjs_real)", |a| {
        initialize(a.long(), a.real())
    }),
    ("tTJSVariant::~ tTJSVariant()", |a| {
        clear(a.long());
        Ok(0)
    }),
    ("void tTJSVariant::Clear()", |a| {
        clear(a.long());
        Ok(0)
    }),
    ("tTJSVariantType tTJSVariant::Type()", kind),
    ("tTJSVariantType tTJSVariant::Type() const", kind),
    ("void tTJSVariant::ChangeClosureObjThis(iTJSDispatch2 *)", |a| {
        let (this, owner) = (a.long(), object::find(a.long()));
        let object = load(this).object()?.clone();
        set(this, Value::bound(object, owner))
    }),
    ("tTJSVariantClosure & tTJSVariant::AsObjectClosure()", |a| {
        let this = closure(a)?;
        for offset in [0, 4] {
            object::add_reference(field(this as u32 + offset) as u32);
        }
        Ok(this)
    }),
    (
        "tTJSVariantClosure & tTJSVariant::AsObjectClosureNoAddRef() const",
        closure,
    ),
    ("tTJSVariant::operator iTJSDispatch2 *()", |a| {
        new_object_field(a, 0)
    }),
    ("iTJSDispatch2 * tTJSVariant::AsObject() const", |a| {
        new_object_field(a, 0)
    }),
    ("iTJSDispatch2 * tTJSVariant::AsObjectNoAddRef() const", |a| {
        object_field(a, 0)
    }),
    ("iTJSDispatch2 * tTJSVariant::AsObjectThis() const", |a| {
        new_object_field(a, 4)
    }),
    ("iTJSDispatch2 * tTJSVariant::AsObjectThisNoAddRef() const", |a| {
        object_field(a, 4)
    }),
    ("void tTJSVariant::ToObject()", |a| {
        let this = a.long();
        load(this).object()?;
        Ok(0)
    }),
    ("void tTJSVariant::ToString()", |a| {
        change(a, |value| Ok(value.string()?.into()))
    }),
    ("void tTJSVariant::ToInteger()", |a| {
        change(a, |value| Ok(value.int()?.into()))
    }),
    ("void tTJSVariant::ToReal()", |a| {
        change(a, |value| Ok(value.real()?.into()))
    }),
    ("void tTJSVariant::ToOctet()", |a| {
        let this = a.long();
        octet_field(this)?;
        Ok(0)
    }),
    ("tjs_uint32 * tTJSVariant::GetHint()", |a| {
        let string = string_field(a.long()).unwrap_or(0);
        Ok(with(|runtime| runtime.hint_address(string)).into())
    }),
    (
        "tTJSVariant & tTJSVariant::operator =(const tTJSVariant &)",
        copy_from,
    ),
    ("void tTJSVariant::CopyRef(const tTJSVariant &)", copy_from),
    ("tTJSVariant & tTJSVariant::operator =(iTJSDispatch2 *)", |a| {
        let (this, object) = (a.long(), a.long());
        set(this, objects(object, 0))
    }),
    ("tTJSVariant & tTJSVariant::SetObject(iTJSDispatch2 *)", |a| {
        let (this, object) = (a.long(), a.long());
        set(this, objects(object, 0))
    }),
    (
        "tTJSVariant & tTJSVariant::SetObject(iTJSDispatch2 *,iTJSDispatch2 *)",
        |a| {
            let (this, object, owner) = (a.long(), a.long(), a.long());
            set(this, objects(object, owner))
        },
    ),
    ("tTJSVariant & tTJSVariant::operator =(tTJSVariantClosure)", |a| {
        let (this, object, owner) = (a.long(), a.long(), a.long());
        set(this, objects(object, owner))
    }),
    (
        "tTJSVariant & tTJSVariant::operator =(tTJSVariantString *)",
        |a| {
            let (this, string) = (a.long(), a.long());
            set(this, string_value(string))
        },
    ),
    ("tTJSVariant & tTJSVariant::operator =(tTJSVariantOctet *)", |a| {
        let (this, octet) = (a.long(), a.long());
        set(this, octet_value(octet))
    }),
    ("tTJSVariant & tTJSVariant::operator =(const tTJSString &)", |a| {
        let (this, text) = (a.long(), a.long());
        set(this, value::text(text))
    }),
    ("tTJSVariant & tTJSVariant::operator =(const tjs_char *)", |a| {
        let (this, text) = (a.long(), a.long());
        set(this, wide(text))
    }),
    ("tTJSVariant & tTJSVariant::operator =(const tjs_nchar *)", |a| {
        let (this, text) = (a.long(), a.long());
        set(this, narrow(text))
    }),
    ("tTJSVariant & tTJSVariant::operator =(bool)", |a| {
        set(a.long(), a.flag())
    }),
    ("tTJSVariant & tTJSVariant::operator =(tjs_int32)", |a| {
        set(a.long(), a.int())
    }),
    ("tTJSVariant & tTJSVariant::operator =(const tTVInteger)", |a| {
        set(a.long(), a.quad() as i64)
    }),
    ("tTJSVariant & tTJSVariant::operator =(tjs_real)", |a| {
        set(a.long(), a.real())
    }),
    (
        "void tTJSVariant::logicalorequal(const tTJSVariant &)",
        update::<10>,
    ),
    (
        "void tTJSVariant::logicalandequal(const tTJSVariant &)",
        update::<11>,
    ),
    ("void tTJSVariant::operator |=(const tTJSVariant &)", update::<2>),
    ("void tTJSVariant::operator ^=(const tTJSVariant &)", update::<3>),
    ("void tTJSVariant::operator &=(const tTJSVariant &)", update::<1>),
    (
        "void tTJSVariant::operator >>=(const tTJSVariant &)",
        update::<12>,
    ),
    (
        "void tTJSVariant::rbitshiftequal(const tTJSVariant &)",
        update::<14>,
    ),
    (
        "void tTJSVariant::operator <<=(const tTJSVariant &)",
        update::<13>,
    ),
    ("void tTJSVariant::operator %=(const tTJSVariant &)", update::<6>),
    ("void tTJSVariant::operator /=(const tTJSVariant &)", update::<7>),
    ("void tTJSVariant::idivequal(const tTJSVariant &)", update::<8>),
    ("void tTJSVariant::operator *=(const tTJSVariant &)", update::<9>),
    ("void tTJSVariant::operator -=(const tTJSVariant &)", update::<4>),
    ("void tTJSVariant::operator +=(const tTJSVariant &)", update::<5>),
    ("void tTJSVariant::increment()", |a| {
        change(a, |value| operate(15, &value, &Value::Void))
    }),
    ("void tTJSVariant::decrement()", |a| {
        change(a, |value| operate(16, &value, &Value::Void))
    }),
    ("void tTJSVariant::logicalnot()", |a| {
        change(a, |value| Ok((!value.truthy()).into()))
    }),
    ("void tTJSVariant::bitnot()", |a| change(a, invert_bits)),
    ("void tTJSVariant::tonumber()", |a| {
        change(a, |value| value.number())
    }),
    ("void tTJSVariant::changesign()", |a| {
        change(a, |value| value.negate())
    }),
    (
        "bool tTJSVariant::NormalCompare(const tTJSVariant &) const",
        |a| test(a, |left, right| Ok(left.equals(right))),
    ),
    (
        "bool tTJSVariant::DiscernCompare(const tTJSVariant &) const",
        |a| test(a, |left, right| Ok(left.identical(right))),
    ),
    (
        "bool tTJSVariant::DiscernCompareStrictReal(const tTJSVariant &) const",
        |a| {
            test(a, |left, right| {
                Ok(match (left, right) {
                    (Value::Real(left), Value::Real(right)) => left.to_bits() == right.to_bits(),
                    _ => left.identical(right),
                })
            })
        },
    ),
    // 名前とは逆に見えるが、原作の `GreaterThan` は、左が小さいときに真になる。
    ("bool tTJSVariant::GreaterThan(const tTJSVariant &) const", |a| {
        test(a, is_less)
    }),
    ("bool tTJSVariant::LittlerThan(const tTJSVariant &) const", |a| {
        test(a, is_greater)
    }),
    ("bool tTJSVariant::IsInstanceOf(const tjs_char *) const", |a| {
        let (this, class) = (load(a.long()), wide(a.long()));
        Ok(this.is_instance_of(&class).into())
    }),
    ("tTJSVariantString * tTJSVariant::AsString() const", |a| {
        let content = load(a.long()).string()?;
        Ok(with(|runtime| runtime.create_string(content.units())).into())
    }),
    ("tTJSVariantString * tTJSVariant::AsStringNoAddRef() const", |a| {
        Ok(string_field(a.long())?.into())
    }),
    ("const tjs_char * tTJSVariant::GetString() const", |a| {
        let string = string_field(a.long())?;
        Ok(with(|runtime| runtime.text_address(string)).into())
    }),
    ("tTJSVariantOctet * tTJSVariant::AsOctet() const", |a| {
        let octet = octet_field(a.long())?;
        with(|runtime| runtime.add_octet_reference(octet));
        Ok(octet.into())
    }),
    ("tTJSVariantOctet * tTJSVariant::AsOctetNoAddRef() const", |a| {
        Ok(octet_field(a.long())?.into())
    }),
    ("tTVInteger tTJSVariant::AsInteger() const", integer),
    ("tTJSVariant::operator tTVInteger() const", integer),
    ("tTJSVariant::operator tjs_int() const", integer),
    ("tTJSVariant::operator bool() const", |a| {
        Ok(load(a.long()).truthy().into())
    }),
    ("tTVReal tTJSVariant::AsReal() const", real),
    ("tTJSVariant::operator tTVReal() const", real),
    ("void tTJSVariant::AsNumber(tTJSVariant &) const", |a| {
        let (this, target) = (load(a.long()), a.long());
        set(target, this.number()?)
    }),
    (
        "tTJSVariant tTJSVariant::operator ||(const tTJSVariant &) const",
        combine::<10>,
    ),
    (
        "tTJSVariant tTJSVariant::operator &&(const tTJSVariant &) const",
        combine::<11>,
    ),
    (
        "tTJSVariant tTJSVariant::operator |(const tTJSVariant &) const",
        combine::<2>,
    ),
    (
        "tTJSVariant tTJSVariant::operator ^(const tTJSVariant &) const",
        combine::<3>,
    ),
    (
        "tTJSVariant tTJSVariant::operator &(const tTJSVariant &) const",
        combine::<1>,
    ),
    (
        "tTJSVariant tTJSVariant::operator >>(const tTJSVariant &) const",
        combine::<12>,
    ),
    (
        "tTJSVariant tTJSVariant::operator <<(const tTJSVariant &) const",
        combine::<13>,
    ),
    (
        "tTJSVariant tTJSVariant::operator %(const tTJSVariant &) const",
        combine::<6>,
    ),
    (
        "tTJSVariant tTJSVariant::operator /(const tTJSVariant &) const",
        combine::<7>,
    ),
    (
        "tTJSVariant tTJSVariant::idiv(const tTJSVariant &) const",
        combine::<8>,
    ),
    (
        "tTJSVariant tTJSVariant::operator *(const tTJSVariant &) const",
        combine::<9>,
    ),
    (
        "tTJSVariant tTJSVariant::operator -(const tTJSVariant &) const",
        combine::<4>,
    ),
    (
        "tTJSVariant tTJSVariant::operator +(const tTJSVariant &) const",
        combine::<5>,
    ),
    ("tTJSVariant tTJSVariant::rbitshift(tjs_int) const", |a| {
        let (target, this, count) = (a.long(), load(a.long()), a.int());
        initialize(target, operate(14, &this, &count.into())?)
    }),
    (
        "tTJSVariant tTJSVariant::operator !=(const tTJSVariant &) const",
        |a| compare(a, |left, right| Ok(!left.equals(right))),
    ),
    (
        "tTJSVariant tTJSVariant::operator ==(const tTJSVariant &) const",
        |a| compare(a, |left, right| Ok(left.equals(right))),
    ),
    (
        "tTJSVariant tTJSVariant::operator <(const tTJSVariant &) const",
        |a| compare(a, is_less),
    ),
    (
        "tTJSVariant tTJSVariant::operator >(const tTJSVariant &) const",
        |a| compare(a, is_greater),
    ),
    (
        "tTJSVariant tTJSVariant::operator <=(const tTJSVariant &) const",
        |a| compare(a, |left, right| Ok(!is_greater(left, right)?)),
    ),
    (
        "tTJSVariant tTJSVariant::operator >=(const tTJSVariant &) const",
        |a| compare(a, |left, right| Ok(!is_less(left, right)?)),
    ),
    ("tTJSVariant tTJSVariant::operator !() const", |a| {
        make(a, |value| Ok((!value.truthy()).into()))
    }),
    ("tTJSVariant tTJSVariant::operator ~() const", |a| {
        make(a, invert_bits)
    }),
    ("tTJSVariant tTJSVariant::operator +() const", |a| {
        make(a, |value| value.number())
    }),
    ("tTJSVariant tTJSVariant::operator -() const", |a| {
        make(a, |value| value.negate())
    }),
    ("void * tTJSVariant::operator new(size_t)", allocate),
    ("void tTJSVariant::operator delete(void *)", deallocate),
    ("void * tTJSVariant::operator new [](size_t)", allocate),
    ("void tTJSVariant::operator delete [](void *)", deallocate),
    ("void * tTJSVariant::operator new(size_t,void *)", place),
    (
        "void ::TJSDoVariantOperation(tjs_int,tTJSVariant &,const tTJSVariant *)",
        |a| {
            let (code, target, other) = (a.long(), a.long(), load(a.long()));
            set(target, operate(code, &load(target), &other)?)
        },
    ),
    ("void tTJSVariantOctet::AddRef()", |a| {
        let octet = a.long();
        with(|runtime| runtime.add_octet_reference(octet));
        Ok(0)
    }),
    ("void tTJSVariantOctet::Release()", release_octet),
    ("void ::TJSDeallocVariantOctet(tTJSVariantOctet *)", release_octet),
    ("tjs_uint tTJSVariantOctet::GetLength() const", |a| {
        Ok(field(a.long()))
    }),
    ("const tjs_uint8 * tTJSVariantOctet::GetData() const", |a| {
        Ok(field(a.long() + 8))
    }),
    (
        "tTJSVariantOctet * ::TJSAllocVariantOctet(const tjs_uint8 *,tjs_uint)",
        new_octet,
    ),
    (
        "tTJSVariantString * ::TJSObjectToString(const tTJSVariantClosure &)",
        |a| {
            let closure = a.long();
            let [object, this] = [closure, closure + 4].map(field);
            let text = format!("(object 0x{object:08X}:0x{this:08X})");
            let units: Vec<u16> = text.encode_utf16().collect();
            Ok(with(|runtime| runtime.create_string(&units)).into())
        },
    ),
    (
        "tTJSVariantString * ::TJSOctetToListString(const tTJSVariantOctet *)",
        |a| {
            let octet = a.long();
            let bytes = with(|runtime| runtime.octet_bytes(octet));
            let list: Vec<String> = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            let units: Vec<u16> = list.join(" ").encode_utf16().collect();
            Ok(with(|runtime| runtime.create_string(&units)).into())
        },
    ),
    (
        "tTJSVariantOctet::tTJSVariantOctet(const tjs_uint8 *,tjs_uint)",
        |a| {
            let (this, data, length) = (a.long(), a.long(), a.long());
            fill_octet(this, &bytes(data, length));
            Ok(this.into())
        },
    ),
    (
        "tTJSVariantOctet::tTJSVariantOctet(const tjs_uint8 *,tjs_uint,const tjs_uint8 *,tjs_uint)",
        |a| {
            let this = a.long();
            let content = [bytes(a.long(), a.long()), bytes(a.long(), a.long())].concat();
            fill_octet(this, &content);
            Ok(this.into())
        },
    ),
    (
        "tTJSVariantOctet::tTJSVariantOctet(const tTJSVariantOctet *,const tTJSVariantOctet *)",
        |a| {
            let (this, first, second) = (a.long(), a.long(), a.long());
            fill_octet(this, &joined(first, second));
            Ok(this.into())
        },
    ),
    ("tTJSVariantOctet::~ tTJSVariantOctet()", |a| {
        let data = field(a.long() + 8) as u32;
        with(|runtime| runtime.release(data));
        Ok(0)
    }),
    (
        "tTJSVariantOctet * ::TJSAllocVariantOctet(const tjs_uint8 *,tjs_uint,const tjs_uint8 *,tjs_uint)",
        |a| create_octet(&[bytes(a.long(), a.long()), bytes(a.long(), a.long())].concat()),
    ),
    (
        "tTJSVariantOctet * ::TJSAllocVariantOctet(const tTJSVariantOctet *,const tTJSVariantOctet *)",
        |a| {
            let (first, second) = (a.long(), a.long());
            create_octet(&joined(first, second))
        },
    ),
    // 長さと中身の順に並んだものを読み、読んだ位置を進める。
    (
        "tTJSVariantOctet * ::TJSAllocVariantOctet(const tjs_uint8 * *)",
        |a| {
            let place = a.long();
            let source = field(place) as u32;
            let length = field(source) as u32;
            with(|runtime| runtime.memory().set_long(place, source + 4 + length));
            create_octet(&bytes(source + 4, length))
        },
    ),
];
