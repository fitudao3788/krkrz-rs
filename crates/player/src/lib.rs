//! ゲームをウィンドウで遊ぶ。

mod app;
mod bridge;
mod controls;
#[cfg(not(target_os = "android"))]
pub mod desktop;
#[cfg(not(target_os = "android"))]
pub mod gamepad;
mod keyboard;
pub mod options;
mod placement;
mod pointer;
mod registry;
mod speaker;
mod system;
mod timing;
mod touch;
mod view;

use std::{fs, rc::Rc, sync::Arc, thread};

use winit::event_loop::EventLoop;

pub use bridge::Message;
pub use controls::{Controls, pad};
pub use system::System;
pub use timing::DisplayTiming;
pub use winit::event::TouchPhase;

use app::App;
use bridge::{PlayerPlatform, Shared};
use krkrz_core::Engine;
use krkrz_launcher::Game;
use options::Check;
use speaker::Peak;

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// スクリプトの深い呼び出しに耐えるスタックの大きさ。
const STACK_SIZE: usize = 256 << 20;

/// 遊ぶゲームと、遊び方。
pub struct Launch {
    /// ゲームを用意する。ゲームのスレッドで呼ばれるので、利用者に選ばせて待ってもよい。遊ばずに終わるときは `None`。
    pub open: Box<dyn FnOnce() -> Result<Option<Game>, String> + Send>,
    pub system: Arc<dyn System>,
    /// ウィンドウに届かない操作を読み続ける処理。専用のスレッドで呼ばれる。
    pub read_inputs: Box<dyn FnOnce(Controls) + Send>,
    pub is_full_screen: bool,
    /// スクリプトの記録を標準出力に出す。
    pub shows_log: bool,
    pub check: Option<Check>,
}

/// ゲームを 1 回動かし、続けて動かし直すなら、そのための指定を返す。
fn play(game: Game, platform: PlayerPlatform) -> Result<Option<String>, String> {
    // スレッドごとにあるエンジンの状態を持ち越さないように、毎回新しいスレッドにする。
    let playing = thread::Builder::new()
        .name("game".into())
        .stack_size(STACK_SIZE)
        .spawn(move || {
            let platform = Rc::new(platform);
            Engine::run(game.settings(), platform.clone()).map(|()| platform.restart_request())
        });
    let playing = playing.map_err(|error| format!("ゲームを始められません: {error}"))?;
    playing.join().unwrap_or_else(|_| Err("異常終了しました".into()))
}

/// ゲームを開き、終わるまで見届ける。
fn host(launch: Launch, shared: &Arc<Shared>) -> Result<(), String> {
    let Some(mut game) = (launch.open)()? else {
        return Ok(());
    };
    fs::create_dir_all(&game.writable).map_err(|error| format!("{}: {error}", game.writable.display()))?;
    let mute = launch.check.as_ref().map(|_| Peak::default());
    let mixer = speaker::start(mute.clone(), shared.clone());
    let result = loop {
        let platform = PlayerPlatform::new(
            shared.clone(),
            mixer.clone(),
            launch.shows_log,
            launch.check.clone(),
            launch.system.clone(),
        );
        let again = game.clone();
        let ended = play(game, platform);
        mixer.clear();
        match ended {
            Ok(Some(arguments)) => {
                shared.tell(Message::Restarted);
                game = again.reopen(&arguments).map_err(|error| error.to_string())?;
            }
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    if let Some(peak) = mute {
        println!("消した音声の最大の振幅 {:.3}", peak.get());
    }
    result
}

fn start_game(launch: Launch, shared: Arc<Shared>) {
    let (failure, system) = (shared.clone(), launch.system.clone());
    let started = thread::Builder::new().name("host".into()).spawn(move || {
        let result = host(launch, &shared);
        if let Err(error) = &result {
            system.show_failure(error);
        }
        shared.tell(Message::Finished(result));
    });
    if let Err(error) = started {
        failure.tell(Message::Finished(Err(format!("ゲームを始められません: {error}"))));
    }
}

/// ゲームが終わるまで、ウィンドウを動かす。
pub fn run(events: EventLoop<Message>, mut launch: Launch) -> Result<(), String> {
    let shared = Shared::new(events.create_proxy());
    let (is_full_screen, is_check) = (launch.is_full_screen, launch.check.is_some());
    let system = launch.system.clone();
    let read_inputs = std::mem::replace(&mut launch.read_inputs, Box::new(|_| {}));
    let start = {
        let shared = shared.clone();
        Box::new(move || start_game(launch, shared))
    };
    if !is_check {
        let controls = Controls::new(shared.clone());
        thread::Builder::new()
            .name("inputs".into())
            .spawn(move || read_inputs(controls))
            .map_err(|error| error.to_string())?;
    }
    let mut app = App::new(shared, system, is_full_screen, is_check, start);
    events.run_app(&mut app).map_err(|error| error.to_string())?;
    if is_check {
        println!("表示 {} 回", app.drawn);
    }
    app.result
}
