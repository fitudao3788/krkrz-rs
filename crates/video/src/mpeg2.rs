//! MPEG-2 の映像の復号。

use krkrz_graphics::Bitmap;
use oxideav_core::{Decoder, Error, ExecutionContext, Frame, Packet, TimeBase, VideoFrame};
use oxideav_mpeg12video::decoder::Mpeg12Decoder;

use crate::yuv::{self, BT601, Planes};

const THREADS: usize = 4;
const CLOCK: i64 = 90_000;

pub enum Status {
    Ready,
    NeedsData,
    Finished,
}

pub struct Mpeg2 {
    decoder: Mpeg12Decoder,
    frame: Option<VideoFrame>,
    /// 1 秒の 90000 分の 1 を単位とする、`frame` の時刻。
    time: Option<i64>,
}

impl Mpeg2 {
    pub fn new() -> Self {
        let mut decoder = Mpeg12Decoder::new("mpeg2video".into());
        decoder.set_execution_context(&ExecutionContext::with_threads(THREADS));
        Self {
            decoder,
            frame: None,
            time: None,
        }
    }

    pub fn reset(&mut self) {
        let _ = self.decoder.reset();
        self.time = None;
    }

    pub fn push(&mut self, bytes: &[u8], time: Option<u64>) -> Option<()> {
        let mut packet = Packet::new(0, TimeBase::new(1, CLOCK), bytes.to_vec());
        packet.pts = time.map(|time| time as i64);
        self.decoder.send_packet(&packet).ok()
    }

    pub fn finish(&mut self) {
        let _ = self.decoder.flush();
    }

    pub fn decode(&mut self) -> Option<Status> {
        loop {
            match self.decoder.receive_frame() {
                Ok(Frame::Video(frame)) => {
                    let length = CLOCK as f64 / self.frame_rate();
                    let next = self.time.map(|time| time + length as i64);
                    self.time = frame.pts.or(next);
                    self.frame = Some(frame);
                    return Some(Status::Ready);
                }
                Ok(_) => {}
                Err(Error::NeedMore) => return Some(Status::NeedsData),
                Err(Error::Eof) => return Some(Status::Finished),
                Err(_) => return None,
            }
        }
    }

    pub fn time(&self) -> Option<u64> {
        self.time?.try_into().ok()
    }

    pub fn size(&self) -> Option<(usize, usize)> {
        let params = self.decoder.output_params()?;
        Some((params.width? as usize, params.height? as usize))
    }

    pub fn frame_rate(&self) -> f64 {
        const USUAL: f64 = 30_000.0 / 1001.0;
        self.decoder
            .output_params()
            .and_then(|params| params.frame_rate)
            .map(|rate| rate.num as f64 / rate.den as f64)
            .filter(|rate| rate.is_normal())
            .unwrap_or(USUAL)
    }

    /// 色の差が縦横とも細かい形式 (4:4:4) なら `None`。
    pub fn picture(&self) -> Option<Bitmap> {
        let (width, height) = self.size()?;
        let [luma, blue, red] = self.frame.as_ref()?.planes.get(..3)?.as_array()?;
        if blue.stride != width.div_ceil(2) {
            return None;
        }
        // 4:2:2 では、色の差を 1 行おきに使う。
        let step = if blue.data.len() / blue.stride > height.div_ceil(2) {
            2
        } else {
            1
        };
        Some(yuv::to_bitmap(
            &Planes {
                width,
                height,
                luma: (&luma.data, luma.stride),
                blue: (&blue.data, blue.stride * step),
                red: (&red.data, red.stride * step),
            },
            BT601,
        ))
    }
}
