//! 吉里吉里Z のうち、OS に依存しない部分。

// Android 向けの clippy は、`const` で書いた `thread_local!` を見分けられない。
#![cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]

/// 値を返さない処理を行ってから `Ok(())` にする。
macro_rules! ok_after {
    ($action:expr) => {{
        $action;
        Ok(())
    }};
}

mod dialog;
pub mod engine;
pub mod events;
pub mod extension;
pub mod font;
pub mod image_file;
mod image_plugins;
mod images;
pub use image_plugins::{ImagePlugin, ImagePlugins};
mod log;
mod menu;
mod native;

pub use native::system::{VERSION, version_information};
pub mod platform;
mod plugins;
pub mod registry;
mod settings;
pub mod storage;
pub mod text;
mod text_box;
pub mod threads;

pub use engine::{Engine, Settings, engine};
