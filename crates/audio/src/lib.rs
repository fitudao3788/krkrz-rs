//! 音声の復号、ループ、ミキシング。OS への出力は含まない。

mod decoder;
mod loops;
mod mixer;
mod opus;
mod tempo;
mod track;

pub use decoder::{AudioSource, Decoder, ReadSeek, media_stream};
pub use loops::{Condition, Label, Link, LoopInfo};
pub use mixer::{Mixer, Voice};
pub use track::{Block, FLAG_COUNT, Track};

pub type Result<T> = std::result::Result<T, String>;
