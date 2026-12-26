//! `GdiPlus.Image` で読む EMF。描くたびに、描く大きさで再生する。

mod context;
mod dib;
mod player;
mod surface;
mod text;

use krkrz_graphics::Bitmap;
use tiny_skia::Transform;

use self::player::Player;
use super::{canvas::Command, metafile, reader::Reader};

const HEADER: u32 = 1;
const SIGNATURE: &[u8] = b" EMF";
const SIGNATURE_AT: usize = 40;
const MILLIMETERS_PER_INCH: f32 = 25.4;

/// `bytes` の先頭から、EMF かどうかを調べる。
pub fn is_emf(bytes: &[u8]) -> bool {
    bytes.starts_with(&HEADER.to_le_bytes())
        && bytes
            .get(SIGNATURE_AT..)
            .is_some_and(|rest| rest.starts_with(SIGNATURE))
}

#[derive(Clone)]
enum Content {
    Emf(Vec<u8>),
    /// GDI+ の記録。
    Plus(Vec<Command>),
}

#[derive(Clone)]
pub struct Emf {
    content: Content,
    /// 左、上、幅、高さ。画素単位。
    pub bounds: [f32; 4],
    /// 1 インチあたりの画素数。
    pub resolution: [f32; 2],
}

impl Emf {
    pub fn new(bytes: Vec<u8>) -> Option<Self> {
        if !is_emf(&bytes) {
            return None;
        }
        let mut reader = Reader(&bytes);
        reader.bytes(24)?;
        // 0.01 mm 単位。
        let [left, top, right, bottom] = reader.integers()?;
        reader.bytes(32)?;
        let [across, down] = reader.integers()?;
        let [width, height] = reader.integers()?;
        let resolution = [across / width, down / height].map(|density| density * MILLIMETERS_PER_INCH);
        if !resolution.iter().all(|value| value.is_finite() && *value > 0.0) {
            return None;
        }
        let pixels = |value: f32, axis: usize| value / 100.0 / MILLIMETERS_PER_INCH * resolution[axis];
        // GDI+ は、右端と下端の画素も大きさに含める。
        const EDGE: f32 = 1.0;
        Some(Self {
            bounds: [
                pixels(left, 0),
                pixels(top, 1),
                pixels(right - left, 0) + EDGE,
                pixels(bottom - top, 1) + EDGE,
            ],
            resolution,
            content: match metafile::decode(&bytes) {
                Some(commands) => Content::Plus(commands),
                None => Content::Emf(bytes),
            },
        })
    }

    /// `from` (左、上、幅、高さ) の部分を、`width`×`height` の画像に描く。
    pub fn render(&self, from: [f32; 4], width: i32, height: i32) -> Bitmap {
        let view =
            |across: f32, down: f32| Transform::from_translate(-from[0], -from[1]).post_scale(across, down);
        let [across, down] = [(width as f32, from[2]), (height as f32, from[3])];
        match &self.content {
            Content::Emf(bytes) => {
                let density = self.resolution.map(|value| value / MILLIMETERS_PER_INCH);
                let view = view(gdi_scale(across), gdi_scale(down));
                let mut player = Player::new(width, height, view, density);
                player.play(bytes);
                player.finish()
            }
            Content::Plus(commands) => {
                let mut image = Bitmap::new(width, height, 0);
                let bounds = image.bounds();
                let view = view(across.0 / across.1, down.0 / down.1);
                for command in commands {
                    command.draw(&mut image, bounds, view, true);
                }
                image
            }
        }
    }
}

/// GDI の記録の拡大率。GDI+ は、拡大するとき、右端と下端の画素どうしを重ねる。
fn gdi_scale((size, from): (f32, f32)) -> f32 {
    if size > from && from > 1.0 {
        (size - 1.0) / (from - 1.0)
    } else {
        size / from
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: u32, values: &[i32]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for value in [kind as i32, values.len() as i32 * 4 + 8].iter().chain(values) {
            bytes.extend(value.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn draws_a_rectangle() {
        let signature = i32::from_le_bytes(SIGNATURE.try_into().unwrap());
        let header = [
            0, 0, 9, 9, 0, 0, 1000, 1000, signature, 0x1_0000, 0, 0, 0, 0, 0, 0, 100, 100, 100, 100,
        ];
        const NULL_PEN: i32 = 0x8000_0008u32 as i32;
        let bytes = [
            record(HEADER, &header),
            record(39, &[1, 0, 0x0000_00ff, 0]),
            record(37, &[1]),
            record(37, &[NULL_PEN]),
            record(43, &[2, 2, 6, 5]),
            record(14, &[0, 16, 20]),
        ]
        .concat();
        let emf = Emf::new(bytes).unwrap();
        assert_eq!(emf.bounds.map(f32::round), [0.0, 0.0, 11.0, 11.0]);
        let image = emf.render([0.0, 0.0, 10.0, 10.0], 10, 10);
        assert_eq!(image.get(2, 2), Some(0xffff_0000));
        assert_eq!(image.get(5, 4), Some(0xffff_0000));
        assert_eq!(image.get(6, 4), Some(0));
        let doubled = emf.render([0.0, 0.0, 10.0, 10.0], 20, 20);
        assert_eq!(doubled.get(11, 9), Some(0xffff_0000));
        // 10 画素を 20 画素にする拡大率は、19 / 9。
        assert_eq!(doubled.get(12, 9), Some(0xffff_0000));
    }
}
