//! PC 用のプレイヤー。

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn run() -> Result<(), String> {
    use krkrz_player::{Launch, desktop::Desktop, gamepad, options::Options};
    use winit::event_loop::EventLoop;

    let Options {
        game,
        writable,
        is_full_screen,
        shows_log,
        check,
    } = Options::parse(std::env::args_os().skip(1))?;
    let events = EventLoop::with_user_event()
        .build()
        .map_err(|error| error.to_string())?;
    let open = Box::new(move || {
        krkrz_launcher::open_game(&game, &writable)
            .map(Some)
            .map_err(|error| error.to_string())
    });
    krkrz_player::run(
        events,
        Launch {
            open,
            system: std::sync::Arc::new(Desktop::default()),
            read_inputs: Box::new(gamepad::read),
            is_full_screen,
            shows_log,
            check,
        },
    )
}

#[cfg(not(target_os = "android"))]
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            krkrz_player::desktop::show_error(&error);
            std::process::ExitCode::FAILURE
        }
    }
}

/// Android では `krkrz-android` がライブラリとして使う。
#[cfg(target_os = "android")]
fn main() {}
