//! Android 用のプレイヤー。OS が読み込むライブラリとして始まる。

#![cfg(target_os = "android")]

mod documents;
mod input;
mod java;
mod library;
mod vsync;

use std::sync::Arc;

use krkrz_player::Launch;
use winit::{
    event_loop::EventLoop,
    platform::android::{EventLoopBuilderExtAndroid, activity::AndroidApp},
};

use java::Java;
use library::Library;

fn run(app: AndroidApp) -> Result<(), String> {
    // 利用者が USB で取り出せる場所を優先する。
    let folder = app
        .external_data_path()
        .or_else(|| app.internal_data_path())
        .ok_or("アプリのフォルダーがありません")?;
    let java = Java::new(app.clone());
    let library = Library::new(java.clone(), folder);
    let events = EventLoop::with_user_event()
        .with_android_app(app)
        .build()
        .map_err(|error| error.to_string())?;
    let inputs = java.clone();
    let launch = Launch {
        open: Box::new(move || Ok(library.choose_game())),
        system: Arc::new(java),
        read_inputs: Box::new(move |controls| {
            vsync::watch(controls.display_timing());
            input::read(inputs, controls);
        }),
        is_full_screen: false,
        shows_log: true,
        check: None,
    };
    krkrz_player::run(events, launch)
}

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    let java = Java::new(app.clone());
    let result = run(app);
    if let Err(error) = result {
        eprintln!("{error}");
    }
    java.finish();
    // イベントの処理は 1 つのプロセスで 1 度しか始められないので、次に開くときは新しいプロセスにする。
    // `exit` の後始末は、まだ動いている OS のスレッドが使うものまで壊すので、すぐに終える。
    // SAFETY: プロセスを終えるだけで、書き込みはすべて済んでいる。
    unsafe { libc::_exit(0) }
}
