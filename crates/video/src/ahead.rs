//! 別のスレッドで、少し先の画像まで復号しておく。

use std::{
    sync::mpsc::{Receiver, Sender, SyncSender, TryRecvError, channel, sync_channel},
    thread,
};

use krkrz_audio::Track;
use krkrz_core::platform::{VideoDecoder, VideoInfo};
use krkrz_graphics::Bitmap;

/// 先に用意しておく画像の数。
const READY_FRAMES: usize = 4;

type Frame = Option<(u64, Bitmap)>;

/// 何回目の移動かと、移る時刻。
struct Seek(u32, u64);

pub struct Ahead {
    info: VideoInfo,
    audio: Option<Track>,
    seeks: Sender<Seek>,
    /// 何回目の移動のあとの画像かを添える。
    frames: Receiver<(u32, Frame)>,
    seek_count: u32,
    has_ended: bool,
}

impl Ahead {
    pub fn new(mut decoder: impl VideoDecoder + Send + 'static) -> Self {
        let (info, audio) = (decoder.info(), decoder.take_audio());
        let (seeks, seek_requests) = channel();
        let (frame_sender, frames) = sync_channel(READY_FRAMES);
        thread::spawn(move || work(&mut decoder, &seek_requests, &frame_sender));
        Self {
            info,
            audio,
            seeks,
            frames,
            seek_count: 0,
            has_ended: false,
        }
    }
}

/// `Ahead` がなくなると、受け渡しに失敗して終わる。
fn work(decoder: &mut impl VideoDecoder, seeks: &Receiver<Seek>, frames: &SyncSender<(u32, Frame)>) {
    let (mut count, mut has_ended) = (0, false);
    loop {
        let request = if has_ended {
            seeks.recv().map_err(|_| TryRecvError::Disconnected)
        } else {
            seeks.try_recv()
        };
        match request {
            Ok(Seek(new_count, milliseconds)) => {
                count = new_count;
                has_ended = false;
                decoder.seek(milliseconds);
                continue;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => return,
        }
        let frame = decoder.read();
        has_ended = frame.is_none();
        if frames.send((count, frame)).is_err() {
            return;
        }
    }
}

impl VideoDecoder for Ahead {
    fn info(&self) -> VideoInfo {
        self.info
    }

    fn read(&mut self) -> Frame {
        while !self.has_ended {
            let (count, frame) = self.frames.recv().ok()?;
            if count == self.seek_count {
                self.has_ended = frame.is_none();
                return frame;
            }
        }
        None
    }

    fn seek(&mut self, milliseconds: u64) {
        self.seek_count = self.seek_count.wrapping_add(1);
        self.has_ended = false;
        // 送れないのは、スレッドが異常終了したときだけ。
        let _ = self.seeks.send(Seek(self.seek_count, milliseconds));
    }

    fn take_audio(&mut self) -> Option<Track> {
        self.audio.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 10 ミリ秒ごとの画像が 20 枚ある動画。
    struct Numbers(u64);

    impl VideoDecoder for Numbers {
        fn info(&self) -> VideoInfo {
            VideoInfo {
                width: 1,
                height: 1,
                frames_per_second: 100.0,
                milliseconds: 200,
            }
        }

        fn read(&mut self) -> Frame {
            let index = self.0;
            self.0 += 1;
            (index < 20).then(|| (index * 10, Bitmap::new(1, 1, 0)))
        }

        fn seek(&mut self, milliseconds: u64) {
            self.0 = milliseconds / 10;
        }

        fn take_audio(&mut self) -> Option<Track> {
            None
        }
    }

    #[test]
    fn seeks_while_reading_ahead() {
        let mut video = Ahead::new(Numbers(0));
        let times = |video: &mut Ahead, count| -> Vec<u64> {
            std::iter::from_fn(|| video.read())
                .take(count)
                .map(|frame| frame.0)
                .collect()
        };
        assert_eq!(times(&mut video, 3), [0, 10, 20]);
        video.seek(150);
        assert_eq!(times(&mut video, 10), [150, 160, 170, 180, 190]);
        assert!(video.read().is_none());
        video.seek(50);
        video.seek(0);
        assert_eq!(times(&mut video, 2), [0, 10]);
    }
}
