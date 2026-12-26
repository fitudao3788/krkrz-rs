//! 動画の復号。Windows では OS の機能を使い、ほかの OS では自前で復号する。

use std::io::Read;

use krkrz_audio::ReadSeek;
use krkrz_core::platform::VideoDecoder;

mod ahead;
mod buffered;
#[cfg(windows)]
mod media_foundation;
mod mp4;
mod mpeg;
mod mpeg2;
mod shared;
#[cfg(windows)]
mod stream;
mod windows_media;
mod yuv;

use shared::SharedReader;

type Opened = Result<Box<dyn VideoDecoder>, String>;

#[cfg(windows)]
pub fn open(source: Box<dyn ReadSeek>) -> Opened {
    let source = SharedReader::new(source).map_err(|error| error.to_string())?;
    // 部品が入っていない環境では、自前の復号を試す。
    media_foundation::open(source.clone()).or_else(|error| portable(source).map_err(|_| error.to_string()))
}

#[cfg(not(windows))]
pub fn open(source: Box<dyn ReadSeek>) -> Opened {
    open_portable(source)
}

/// OS の機能を使わずに開く。WMV、MP4 (H.264)、MPEG-1 と MPEG-2 に対応する。
pub fn open_portable(source: Box<dyn ReadSeek>) -> Opened {
    portable(SharedReader::new(source).map_err(|error| error.to_string())?)
}

fn portable(source: SharedReader) -> Opened {
    let mut start = [0; 12];
    source
        .clone()
        .read_exact(&mut start)
        .map_err(|error| error.to_string())?;
    match start {
        [0, 0, 1, ..] => mpeg::open(&source),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => mp4::open(&source),
        _ => windows_media::open(source).map_err(|error| error.to_string()),
    }
}
