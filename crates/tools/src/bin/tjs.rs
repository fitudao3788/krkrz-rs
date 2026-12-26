//! 自作のスクリプトを 1 つ実行する。`print` で標準出力に書ける。

use std::{error::Error, fs};

use krkrz_tjs2::{Object, Value};

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args().nth(1).ok_or("使い方: tjs <スクリプト>")?;
    let source = krkrz_core::text::decode(&fs::read(&path)?)?;
    krkrz_tjs2::initialize();
    let print = Object::function(|call| {
        println!(
            "{}",
            call.args
                .iter()
                .map(Value::to_display)
                .collect::<Vec<_>>()
                .join(" ")
        );
        Ok(Value::Void)
    });
    krkrz_tjs2::global().define("print", print.into());
    krkrz_tjs2::execute(&source, &path, None)?;
    Ok(())
}
