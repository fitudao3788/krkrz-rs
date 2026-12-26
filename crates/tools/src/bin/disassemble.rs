//! ゲームのスクリプトから、指定した関数の命令か、指定した範囲の行だけを表示する。

use std::error::Error;

use krkrz_tools::open_game;

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [game, script, function] = arguments.as_slice() else {
        return Err("使い方: disassemble <ゲームのフォルダー> <スクリプト> <関数名か 開始行-終了行>".into());
    };
    let mut storage = open_game(game.as_ref(), "".as_ref())?.storage();
    krkrz_tjs2::initialize();
    for archive in ["data.xp3>", "others.xp3>", "patch.xp3>"] {
        storage.add_auto_path_recursive(archive);
    }
    let bytes = storage.read(script)?;
    let lines = function
        .split_once('-')
        .and_then(|(start, end)| Some((start.parse::<usize>().ok()?, end.parse::<usize>().ok()?)));
    if let Some((start, end)) = lines {
        let text = String::from_utf16_lossy(&krkrz_core::text::decode(&bytes)?);
        for (index, line) in text.lines().enumerate().take(end).skip(start.max(1) - 1) {
            println!("{} {line}", index + 1);
        }
        return Ok(());
    }
    let program = match krkrz_tjs2::load_program(&bytes, script)? {
        Some(program) => program,
        None => krkrz_tjs2::compile(&krkrz_core::text::decode(&bytes)?, script)?,
    };
    print!("{}", krkrz_tjs2::disassemble(&program, function));
    Ok(())
}
