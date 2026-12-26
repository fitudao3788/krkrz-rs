//! スクリプトの値と型変換。

use std::{cmp::Ordering, rc::Rc};

use crate::{Error, Object, Result, Str, number};

#[derive(Clone, Default)]
pub enum Value {
    #[default]
    Void,
    Integer(i64),
    Real(f64),
    String(Str),
    Octet(Rc<[u8]>),
    /// 本体と、呼び出すときの `this`。
    Object(Option<Object>, Option<Object>),
}

impl Value {
    pub const NULL: Self = Self::Object(None, None);

    pub fn bound(object: Object, this: Option<Object>) -> Self {
        Self::Object(Some(object), this)
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Void => "void",
            Self::Integer(_) => "Integer",
            Self::Real(_) => "Real",
            Self::String(_) => "String",
            Self::Octet(_) => "Octet",
            Self::Object(..) => "Object",
        }
    }

    pub fn is_void(&self) -> bool {
        matches!(self, Self::Void)
    }

    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Self::Object(object, _) => object.as_ref(),
            _ => None,
        }
    }

    /// `null` やオブジェクト以外では例外にする。
    pub fn object(&self) -> Result<&Object> {
        match self {
            Self::Object(Some(object), _) => Ok(object),
            Self::Object(None, _) => Err(Error::message("null オブジェクトにアクセスしようとしました")),
            _ => Err(self.convert_error("Object")),
        }
    }

    fn convert_error(&self, target: &str) -> Error {
        let shown: String = self.to_display().chars().take(60).collect();
        Error::message(format!(
            "({}){shown} から {target} へ型を変換できません",
            self.type_name()
        ))
    }

    pub fn truthy(&self) -> bool {
        match self {
            Self::Void => false,
            Self::Integer(value) => *value != 0,
            Self::Real(value) => *value != 0.0,
            Self::String(value) => number::parse(value.units()).integer() != 0,
            Self::Octet(_) => true,
            Self::Object(object, _) => object.is_some(),
        }
    }

    /// 整数または実数にする。
    pub fn number(&self) -> Result<Value> {
        match self {
            Self::Void => Ok(Self::Integer(0)),
            Self::Integer(_) | Self::Real(_) => Ok(self.clone()),
            Self::String(value) => Ok(number::parse(value.units())),
            _ => Err(self.convert_error("数値")),
        }
    }

    /// 数値型の中身を整数にする。
    fn integer(&self) -> i64 {
        match self {
            Self::Integer(value) => *value,
            Self::Real(value) => *value as i64,
            _ => 0,
        }
    }

    pub fn int(&self) -> Result<i64> {
        match self {
            Self::Integer(value) => Ok(*value),
            _ => Ok(self.number()?.integer()),
        }
    }

    pub fn real(&self) -> Result<f64> {
        Ok(match self.number()? {
            Self::Integer(value) => value as f64,
            Self::Real(value) => value,
            _ => 0.0,
        })
    }

    pub fn string(&self) -> Result<Str> {
        Ok(match self {
            Self::Void => Str::empty(),
            Self::String(value) => value.clone(),
            Self::Integer(value) => {
                let mut buffer = [0u16; 20];
                let mut start = buffer.len();
                let mut rest = value.unsigned_abs();
                loop {
                    start -= 1;
                    buffer[start] = b'0' as u16 + (rest % 10) as u16;
                    rest /= 10;
                    if rest == 0 {
                        break;
                    }
                }
                if *value < 0 {
                    start -= 1;
                    buffer[start] = b'-' as u16;
                }
                Str::from_units(&buffer[start..])
            }
            Self::Real(value) => number::real_to_string(*value).into(),
            Self::Object(object, this) => {
                let address = |object: &Option<Object>| object.as_ref().map_or(0, Object::address);
                format!("(object 0x{:08X}:0x{:08X})", address(object), address(this)).into()
            }
            Self::Octet(_) => return Err(self.convert_error("String")),
        })
    }

    /// エラー表示などに使う、失敗しない文字列化。
    pub fn to_display(&self) -> String {
        match self {
            Self::Octet(bytes) => format!("<% {} バイト %>", bytes.len()),
            _ => self
                .string()
                .map_or_else(|_| String::new(), |text| text.to_string()),
        }
    }

    /// `==`
    pub fn equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => a == b,
            (Self::String(a), Self::String(b)) => a == b,
            (Self::Octet(a), Self::Octet(b)) => a == b,
            (Self::Object(a, _), Self::Object(b, _)) => a == b,
            (Self::Void, Self::Void) => true,
            (Self::String(_), _) | (_, Self::String(_)) => {
                matches!((self.string(), other.string()), (Ok(a), Ok(b)) if a == b)
            }
            (Self::Void, value) | (value, Self::Void) => match value {
                Self::Integer(value) => *value == 0,
                Self::Real(value) => *value == 0.0,
                _ => false,
            },
            _ => matches!((self.real(), other.real()), (Ok(a), Ok(b)) if a == b),
        }
    }

    /// `===`
    pub fn identical(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Object(a, a_this), Self::Object(b, b_this)) => a == b && a_this == b_this,
            (Self::Real(a), Self::Real(b)) => a == b,
            (Self::Void, Self::Void)
            | (Self::Integer(_), Self::Integer(_))
            | (Self::String(_), Self::String(_))
            | (Self::Octet(_), Self::Octet(_)) => self.equals(other),
            _ => false,
        }
    }

    /// NaN との比較では `None`。
    pub fn compare(&self, other: &Self) -> Result<Option<Ordering>> {
        Ok(match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => Some(a.cmp(b)),
            (Self::String(a), Self::String(b)) => Some(a.cmp(b)),
            _ => self.real()?.partial_cmp(&other.real()?),
        })
    }

    pub fn add(&self, other: &Self) -> Result<Self> {
        Ok(match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => Self::Integer(a.wrapping_add(*b)),
            (Self::String(_), _) | (_, Self::String(_)) => {
                Self::String(self.string()?.concat(&other.string()?))
            }
            (Self::Octet(a), Self::Octet(b)) => Self::Octet([&a[..], &b[..]].concat().into()),
            (Self::Void, Self::Integer(_) | Self::Real(_)) => other.clone(),
            (Self::Integer(_) | Self::Real(_), Self::Void) => self.clone(),
            _ => Self::Real(self.real()? + other.real()?),
        })
    }

    fn arithmetic(&self, other: &Self, int: fn(i64, i64) -> i64, real: fn(f64, f64) -> f64) -> Result<Self> {
        Ok(match (self.number()?, other.number()?) {
            (Self::Integer(a), Self::Integer(b)) => Self::Integer(int(a, b)),
            (a, b) => Self::Real(real(a.real()?, b.real()?)),
        })
    }

    pub fn subtract(&self, other: &Self) -> Result<Self> {
        self.arithmetic(other, i64::wrapping_sub, |a, b| a - b)
    }

    pub fn multiply(&self, other: &Self) -> Result<Self> {
        self.arithmetic(other, i64::wrapping_mul, |a, b| a * b)
    }

    pub fn divide(&self, other: &Self) -> Result<Self> {
        Ok(Self::Real(self.real()? / other.real()?))
    }

    fn divisor(&self) -> Result<i64> {
        match self.int()? {
            0 => Err(Error::message("0 で除算をしようとしました")),
            divisor => Ok(divisor),
        }
    }

    pub fn integer_divide(&self, other: &Self) -> Result<Self> {
        let divisor = other.divisor()?;
        Ok(Self::Integer(self.int()?.wrapping_div(divisor)))
    }

    pub fn remainder(&self, other: &Self) -> Result<Self> {
        let divisor = other.divisor()?;
        Ok(Self::Integer(self.int()?.wrapping_rem(divisor)))
    }

    pub fn negate(&self) -> Result<Self> {
        Ok(match self.number()? {
            Self::Integer(value) => Self::Integer(value.wrapping_neg()),
            value => Self::Real(-value.real()?),
        })
    }

    pub fn is_instance_of(&self, class: &Str) -> bool {
        match self {
            Self::Void => false,
            Self::Integer(_) | Self::Real(_) => class.eq_str("Number"),
            Self::String(_) => class.eq_str("String"),
            Self::Octet(_) => class.eq_str("Octet"),
            Self::Object(object, _) => object.as_ref().is_some_and(|object| object.is_instance_of(class)),
        }
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Integer(i64::from(value))
    }
}

macro_rules! from_integer {
    ($($kind:ty)*) => {$(
        impl From<$kind> for Value {
            fn from(value: $kind) -> Self {
                Self::Integer(value as i64)
            }
        }
    )*};
}
from_integer!(i32 u32 i64 u64 usize u8 u16);

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Real(value)
    }
}

impl From<Str> for Value {
    fn from(value: Str) -> Self {
        Self::String(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::String(value.into())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::String(value.into())
    }
}

impl From<Object> for Value {
    fn from(value: Object) -> Self {
        Self::Object(Some(value.clone()), Some(value))
    }
}

impl From<Option<Object>> for Value {
    fn from(value: Option<Object>) -> Self {
        value.map_or(Self::NULL, Self::from)
    }
}

/// スクリプトの値から、エンジン側の型への変換。
pub trait FromValue: Sized {
    fn from_value(value: &Value) -> Result<Self>;
}

macro_rules! from_value {
    ($($kind:ty: $value:ident => $convert:expr),* $(,)?) => {$(
        impl FromValue for $kind {
            fn from_value($value: &Value) -> Result<Self> {
                $convert
            }
        }
    )*};
}

from_value! {
    bool: value => Ok(value.truthy()),
    i64: value => value.int(),
    // 負の数は 0 とする。
    usize: value => Ok(value.int()?.max(0) as usize),
    u64: value => Ok(value.int()?.max(0) as u64),
    i32: value => Ok(value.int()? as i32),
    u32: value => Ok(value.int()? as u32),
    u8: value => Ok(value.int()? as u8),
    f64: value => value.real(),
    f32: value => Ok(value.real()? as f32),
    Str: value => value.string(),
    String: value => Ok(value.string()?.to_string()),
    Value: value => Ok(value.clone()),
    Object: value => value.object().cloned(),
}
