//! 吉里吉里の本体が DLL に提供する関数。関数は、C++ での宣言の文字列で探される。

mod application;
mod audio;
mod class;
mod conversions;
mod glyphs;
mod graphic_plugins;
mod images;
mod lent_pixels;
mod media;
mod object;
mod pixels;
mod rows;
mod scan_image;
mod string;
mod system;
mod tlg;
mod transition;
mod value;
mod variant;

use krkrz_tjs2::{Error, Result, Value};

pub use lent_pixels::LentPixels;

use crate::runtime::{Arguments, Cleanup, HostFunction, Runtime, call, state, with};

pub fn register(runtime: &mut Runtime) {
    let groups = [
        variant::FUNCTIONS,
        string::FUNCTIONS,
        class::FUNCTIONS,
        system::FUNCTIONS,
        media::FUNCTIONS,
        pixels::FUNCTIONS,
        scan_image::FUNCTIONS,
        transition::FUNCTIONS,
        application::FUNCTIONS,
        conversions::FUNCTIONS,
        glyphs::COLOR_MAPS,
        glyphs::FUNCTIONS,
        images::FUNCTIONS,
        tlg::FUNCTIONS,
        audio::FUNCTIONS,
        graphic_plugins::FUNCTIONS,
    ];
    for (name, function) in groups.into_iter().flatten() {
        runtime.add_function(name, *function);
    }
    pixels::register(runtime);
}

/// `TJSDoVariantOperation` などで使う、演算の番号。
fn operate(code: u32, left: &Value, right: &Value) -> Result<Value> {
    let shift = || right.int().map(|count| count as u32 & 63);
    Ok(match code {
        1 => Value::Integer(left.int()? & right.int()?),
        2 => Value::Integer(left.int()? | right.int()?),
        3 => Value::Integer(left.int()? ^ right.int()?),
        4 => left.subtract(right)?,
        5 => left.add(right)?,
        6 => left.remainder(right)?,
        7 => left.divide(right)?,
        8 => left.integer_divide(right)?,
        9 => left.multiply(right)?,
        10 => (left.truthy() || right.truthy()).into(),
        11 => (left.truthy() && right.truthy()).into(),
        12 => Value::Integer(left.int()? >> shift()?),
        13 => Value::Integer(left.int()? << shift()?),
        14 => Value::Integer((left.int()? as u64 >> shift()?) as i64),
        15 => left.number()?.add(&Value::Integer(1))?,
        16 => left.number()?.subtract(&Value::Integer(1))?,
        _ => return Err(Error::InvalidParameter),
    })
}

/// 名前の並びから、関数の並びを作る。1 つでもなければ、偽を返す。
fn query(arguments: &mut Arguments, read: fn(&mut Runtime, u32) -> String) -> Result<u64> {
    let (_, names, functions, count) = (
        arguments.long(),
        arguments.long(),
        arguments.long(),
        arguments.long(),
    );
    with(|runtime| {
        let mut found_all = true;
        for index in 0..count {
            let name = runtime.memory().long(names + index * 4);
            let name = read(runtime, name);
            let function = runtime.find_function(&name).unwrap_or(0);
            if function == 0 {
                let message = format!("DLL の使う関数 {name} には対応していません");
                match krkrz_core::engine::try_engine() {
                    Some(engine) => engine.log(&message),
                    None => eprintln!("{message}"),
                }
                found_all = false;
            }
            runtime.memory().set_long(functions + index * 4, function);
        }
        Ok(found_all.into())
    })
}

/// 本体の関数を調べるためのオブジェクト (`iTVPFunctionExporter`)。
const EXPORTER: &[HostFunction] = &[
    |a| {
        query(a, |runtime, name| {
            String::from_utf16_lossy(&runtime.memory().wide_text(name))
        })
    },
    |a| {
        query(a, |runtime, name| {
            String::from_utf8_lossy(&runtime.memory().narrow_text(name)).into_owned()
        })
    },
];

/// 読み込んだ DLL に、本体の関数を使わせて、クラスなどを登録させる。
pub fn link(name: &str) -> Result<()> {
    state::<LentPixels>().install();
    let (function, exporter) = with(|runtime| {
        let module = runtime.modules.iter().rev().find(|module| module.name == name);
        let function = module.and_then(|module| module.export("V2Link"));
        let table = runtime.table("iTVPFunctionExporter", Cleanup::Caller, EXPORTER);
        let exporter = runtime.allocate(4);
        runtime.memory().set_long(exporter, table);
        (function, exporter)
    });
    let function = function.ok_or_else(|| Error::message("吉里吉里のプラグインではありません"))?;
    object::check(call(function, &[exporter])?)?;
    Ok(())
}
