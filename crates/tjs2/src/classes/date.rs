//! `Date` クラス。

use std::{cell::Cell, rc::Rc};

use jiff::{Timestamp, ZonedDateTime, civil::DateTime, tz::TimeZone};

use crate::{Call, ClassBuilder, Error, Native, Object, Result, Value};

/// 1970 年からの秒数。
struct Date(Cell<i64>);

impl Native for Date {}

fn this(call: &Call) -> Result<Rc<Date>> {
    call.native()
}

fn local(call: &Call) -> Result<ZonedDateTime> {
    let seconds = this(call)?.0.get();
    let timestamp = Timestamp::from_second(seconds).map_err(|_| Error::message("日時が範囲外です"))?;
    Ok(ZonedDateTime::new(timestamp, TimeZone::system()))
}

/// `HH:MM:SS` の形の、今の時刻。
pub fn local_time() -> String {
    ZonedDateTime::now().strftime("%H:%M:%S").to_string()
}

/// 範囲を超えた月や日は、C の `mktime` と同じく繰り上げる。
fn to_seconds([year, month, day, hour, minute, second]: [i64; 6]) -> Result<i64> {
    let year = year + month.div_euclid(12);
    let month = month.rem_euclid(12) + 1;
    let start = i16::try_from(year)
        .ok()
        .and_then(|year| DateTime::new(year, month as i8, 1, 0, 0, 0, 0).ok());
    let start = start.ok_or_else(|| Error::message("日時が範囲外です"))?;
    let offset = jiff::Span::new()
        .try_days(day - 1)
        .and_then(|span| span.try_hours(hour))
        .and_then(|span| span.try_minutes(minute))
        .and_then(|span| span.try_seconds(second));
    let zoned = offset
        .and_then(|span| start.checked_add(span))
        .and_then(|date| TimeZone::system().to_zoned_datetime(date));
    zoned
        .map(|date| date.timestamp().as_second())
        .map_err(|_| Error::message("日時が範囲外です"))
}

fn fields(date: &ZonedDateTime) -> [i64; 6] {
    [
        date.year().into(),
        i64::from(date.month()) - 1,
        date.day().into(),
        date.hour().into(),
        date.minute().into(),
        date.second().into(),
    ]
}

fn set_field(call: &Call, index: usize) -> Result<Value> {
    call.require(1)?;
    let mut fields = fields(&local(call)?);
    fields[index] = call.arg(0).int()?;
    this(call)?.0.set(to_seconds(fields)?);
    Ok(Value::Void)
}

/// `2024/1/2 3:04:05` のような日時を読む。
fn parse(text: &str) -> Result<i64> {
    let numbers: Vec<i64> = text
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map_while(|part| part.parse().ok())
        .take(6)
        .collect();
    let [year, month, day, rest @ ..] = numbers.as_slice() else {
        return Err(Error::message("日時として読めません"));
    };
    let time = |index: usize| rest.get(index).copied().unwrap_or(0);
    to_seconds([*year, month - 1, *day, time(0), time(1), time(2)])
}

fn construct(call: &Call) -> Result<Value> {
    let seconds = match call.args {
        [] | [Value::Void] => Timestamp::now().as_second(),
        [Value::String(text)] => parse(&text.to_string())?,
        args => {
            let mut fields = [1970, 0, 1, 0, 0, 0];
            for (field, value) in fields.iter_mut().zip(args) {
                if !value.is_void() {
                    *field = value.int()?;
                }
            }
            to_seconds(fields)?
        }
    };
    this(call)?.0.set(seconds);
    Ok(Value::Void)
}

/// 指定した時刻の `Date` を作る。
pub fn from_timestamp_ms(milliseconds: i64) -> Result<Value> {
    let class = crate::global().get("Date")?;
    let date = class.object()?.create(&[])?;
    date.object()?.call("setTime", &[milliseconds.into()])?;
    Ok(date)
}

pub fn register(global: &Object) {
    ClassBuilder::new("Date", |this| this.attach(Rc::new(Date(Cell::new(0)))))
        .constructor(construct)
        .method("setYear", |call| set_field(call, 0))
        .method("setMonth", |call| set_field(call, 1))
        .method("setDate", |call| set_field(call, 2))
        .method("setHours", |call| set_field(call, 3))
        .method("setMinutes", |call| set_field(call, 4))
        .method("setSeconds", |call| set_field(call, 5))
        .method("setTime", |call| {
            call.require(1)?;
            this(call)?.0.set((call.arg(0).real()? / 1000.0) as i64);
            Ok(Value::Void)
        })
        .method("getYear", |call| Ok(fields(&local(call)?)[0].into()))
        .method("getMonth", |call| Ok(fields(&local(call)?)[1].into()))
        .method("getDate", |call| Ok(fields(&local(call)?)[2].into()))
        .method("getHours", |call| Ok(fields(&local(call)?)[3].into()))
        .method("getMinutes", |call| Ok(fields(&local(call)?)[4].into()))
        .method("getSeconds", |call| Ok(fields(&local(call)?)[5].into()))
        .method("getDay", |call| {
            Ok(i64::from(local(call)?.weekday().to_sunday_zero_offset()).into())
        })
        .method("getTime", |call| Ok((this(call)?.0.get() * 1000).into()))
        .method("parse", |call| {
            this(call)?.0.set(parse(&call.arg(0).string()?.to_string())?);
            Ok(Value::Void)
        })
        .static_method("getTimezoneOffset", |_| {
            Ok(i64::from(-ZonedDateTime::now().offset().seconds() / 60).into())
        })
        .register(global);
}
