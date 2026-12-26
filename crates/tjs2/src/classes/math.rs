//! `Math` クラス。

use std::f64::consts;

use super::random;
use crate::{Call, ClassBuilder, Object, Result, Value};

fn real(call: &Call, function: fn(f64) -> f64) -> Result<Value> {
    call.require(1)?;
    Ok(function(call.arg(0).real()?).into())
}

pub fn register(global: &Object) {
    ClassBuilder::new("Math", |_| {})
        .static_method("abs", |call| {
            call.require(1)?;
            Ok(match call.arg(0).number()? {
                Value::Integer(value) => Value::Integer(value.wrapping_abs()),
                value => Value::Real(value.real()?.abs()),
            })
        })
        .static_method("acos", |call| real(call, f64::acos))
        .static_method("asin", |call| real(call, f64::asin))
        .static_method("atan", |call| real(call, f64::atan))
        .static_method("atan2", |call| {
            call.require(2)?;
            Ok(call.arg(0).real()?.atan2(call.arg(1).real()?).into())
        })
        .static_method("ceil", |call| real(call, f64::ceil))
        .static_method("exp", |call| real(call, f64::exp))
        .static_method("floor", |call| real(call, f64::floor))
        .static_method("log", |call| real(call, f64::ln))
        .static_method("pow", |call| {
            call.require(2)?;
            Ok(call.arg(0).real()?.powf(call.arg(1).real()?).into())
        })
        .static_method("max", |call| {
            let mut result = f64::NEG_INFINITY;
            for value in call.args {
                result = result.max(value.real()?);
            }
            Ok(result.into())
        })
        .static_method("min", |call| {
            let mut result = f64::INFINITY;
            for value in call.args {
                result = result.min(value.real()?);
            }
            Ok(result.into())
        })
        .static_method("random", |_| Ok(random::shared_real().into()))
        .static_method("round", |call| real(call, |value| (value + 0.5).floor()))
        .static_method("sin", |call| real(call, f64::sin))
        .static_method("cos", |call| real(call, f64::cos))
        .static_method("sqrt", |call| real(call, f64::sqrt))
        .static_method("tan", |call| real(call, f64::tan))
        .constant("E", consts::E)
        .constant("LOG2E", consts::LOG2_E)
        .constant("LOG10E", consts::LOG10_E)
        .constant("LN10", consts::LN_10)
        .constant("LN2", consts::LN_2)
        .constant("PI", consts::PI)
        .constant("SQRT1_2", consts::FRAC_1_SQRT_2)
        .constant("SQRT2", consts::SQRT_2)
        .register(global);
}
