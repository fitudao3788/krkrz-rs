//! ウィンドウも音も出さずにゲームを動かし、進み具合を調べる。

use std::path::PathBuf;

use krkrz_tools::virtual_platform::{in_large_stack, run};

fn main() {
    in_large_stack(|| {
        let mut arguments = std::env::args_os().skip(1);
        let usage = "使い方: headless <ゲームのフォルダー> <書き込み用のフォルダー> [動かす秒数]";
        let game = PathBuf::from(arguments.next().ok_or(usage)?);
        let writable = PathBuf::from(arguments.next().ok_or(usage)?);
        let seconds = arguments
            .next()
            .and_then(|value| value.to_str()?.parse::<u64>().ok())
            .unwrap_or(10);
        let next_inputs = Box::new(move |platform: &_| {
            (krkrz_tools::virtual_platform::VirtualPlatform::time(platform) < seconds * 1000).then(Vec::new)
        });
        let platform = run(&game, &writable, next_inputs, Box::new(|line| println!("{line}")))?;
        println!(
            "{} 秒分を実行し、画面を {} 回更新しました",
            platform.time() / 1000,
            platform.frames.get()
        );
        Ok(())
    });
}
