//! スクリプトに公開するクラス。

mod async_trigger;
pub mod bitmap;
mod clipboard;
mod debug;
mod font;
mod image_function;
pub mod layer;
pub mod layer_tree_owner;
mod plugins;
pub mod rect;
mod scripts;
pub mod sound;
pub mod storages;
pub mod system;
pub mod timer;
pub mod video;
mod video_mixer;
mod vocoder;
pub mod window;

use krkrz_tjs2::Object;

pub fn register(global: &Object) {
    system::register(global);
    storages::register(global);
    scripts::register(global);
    debug::register(global);
    plugins::register(global);
    timer::register(global);
    video::register(global);
    async_trigger::register(global);
    rect::register(global);
    bitmap::register(global);
    font::register(global);
    clipboard::register(global);
    image_function::register(global);
    layer::register(global);
    layer_tree_owner::register(global);
    window::register(global);
    sound::register(global);
}
