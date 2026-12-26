//! エラーと、スクリプトが投げた例外。

use std::fmt;

use crate::{Object, Str, Value};

pub type Result<T> = std::result::Result<T, Error>;

/// メンバーの操作に失敗した理由。検索を続けるかどうかの判断にも使う。
#[derive(Clone)]
pub enum Error {
    MemberNotFound,
    NotImplemented,
    InvalidParameter,
    BadParameterCount,
    InvalidType,
    InvalidObject,
    AccessDenied,
    Thrown(Box<Thrown>),
}

/// スクリプトで `catch` できる例外。
#[derive(Clone)]
pub struct Thrown {
    /// `throw` された値。エンジン内のエラーでは `Void`。
    pub value: Value,
    pub message: String,
    pub trace: Vec<String>,
}

impl Error {
    pub fn message(message: impl Into<String>) -> Self {
        Self::Thrown(Box::new(Thrown {
            value: Value::Void,
            message: message.into(),
            trace: Vec::new(),
        }))
    }

    pub fn thrown(value: Value) -> Self {
        let message = value
            .as_object()
            .and_then(|object| object.get("message").ok())
            .map_or_else(|| value.to_display(), |message| message.to_display());
        Self::Thrown(Box::new(Thrown {
            value,
            message,
            trace: Vec::new(),
        }))
    }

    /// 失敗したメンバー名を添えて、スクリプトの例外に変える。
    pub fn with_member(self, name: impl FnOnce() -> String) -> Self {
        let message = match self {
            Self::Thrown(_) => return self,
            Self::MemberNotFound => format!("メンバ \"{}\" が見つかりません", name()),
            Self::NotImplemented => format!("呼び出そうとした機能 \"{}\" は未実装です", name()),
            Self::InvalidParameter => format!("不正な引数です ({})", name()),
            Self::BadParameterCount => format!("引数の数が不正です ({})", name()),
            Self::InvalidType => format!("関数ではないかプロパティの種類が違います ({})", name()),
            Self::InvalidObject => format!("オブジェクトはすでに無効化されています ({})", name()),
            Self::AccessDenied => {
                format!(
                    "読み込み専用あるいは書き込み専用プロパティ \"{}\" への操作です",
                    name()
                )
            }
        };
        Self::message(message)
    }

    pub fn traced(self, place: impl FnOnce() -> String) -> Self {
        let mut error = self.with_member(String::new);
        if let Self::Thrown(thrown) = &mut error
            && thrown.trace.len() < 32
        {
            thrown.trace.push(place());
        }
        error
    }

    /// `catch` の変数に入れる値。
    pub fn into_value(self) -> Value {
        let Self::Thrown(thrown) = self.with_member(String::new) else {
            unreachable!()
        };
        if !matches!(thrown.value, Value::Void) {
            return thrown.value;
        }
        let exception = Object::plain();
        exception.add_class_name(Str::from("Exception"));
        exception.define("message", Value::from(thrown.message.as_str()));
        exception.define("trace", Value::from(thrown.trace.join(" <-- ")));
        Value::from(exception)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::Thrown(thrown) = self.clone().with_member(String::new) else {
            unreachable!()
        };
        formatter.write_str(&thrown.message)?;
        for place in &thrown.trace {
            write!(formatter, "\n    {place}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::message(error.to_string())
    }
}
