//! 繰り返して敷き詰める模様。

use std::io;

use crate::{
    Bitmap, Rect,
    load::invalid,
    psd::{ColorMode, Descriptor, Psd, Reader, area, planes::to_pixels},
};

#[derive(Clone)]
pub struct PatternFill {
    tile: Bitmap,
    scale: f64,
    /// 始まりをレイヤーに合わせるか。
    pub is_aligned: bool,
    pub phase: (f64, f64),
}

impl PatternFill {
    pub fn read(psd: &Psd, info: &Descriptor) -> Option<Self> {
        let id = info.child("Ptrn")?.text("Idnt");
        let scale = info.number("Scl ").unwrap_or(100.0) / 100.0;
        let phase = info.child("phase");
        let along = |name| phase.and_then(|phase| phase.number(name)).unwrap_or(0.0);
        Some(Self {
            tile: psd.pattern(id.trim_end_matches('\0'))?,
            scale: if scale > 0.0 { scale } else { 1.0 },
            is_aligned: info.flag("Algn").unwrap_or(true),
            phase: (along("Hrzn"), along("Vrtc")),
        })
    }

    /// `area` の画素を描く。`origin` は、模様の始まる場所。
    pub fn draw(&self, area: Rect, origin: (f64, f64)) -> Bitmap {
        let (width, height) = (self.tile.width(), self.tile.height());
        let mut image = Bitmap::new(area.width(), area.height(), 0);
        let is_scaled = (self.scale - 1.0).abs() > 1e-9;
        image.for_each_row(image.bounds(), |y, row| {
            let y = f64::from(area.top + y) - origin.1;
            for (x, pixel) in (area.left..).zip(row) {
                let x = f64::from(x) - origin.0;
                if !is_scaled {
                    let place =
                        |value: f64, side: i32| ((value + 0.5).floor() as i64).rem_euclid(side.into());
                    *pixel = self.tile.row(place(y, height) as i32)[place(x, width) as usize];
                    continue;
                }
                let (x, y) = (x / self.scale, y / self.scale);
                let (left, top) = (x.floor(), y.floor());
                let (across, down) = ((x - left) as f32, (y - top) as f32);
                let corner = |right: i64, below: i64| {
                    let y = (top as i64 + below).rem_euclid(height.into());
                    let x = (left as i64 + right).rem_euclid(width.into());
                    self.tile.row(y as i32)[x as usize].to_be_bytes().map(f32::from)
                };
                let corners = [corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1)];
                *pixel = u32::from_be_bytes(std::array::from_fn(|channel| {
                    let [one, two, three, four] = corners.map(|corner| corner[channel]);
                    let upper = one * (1.0 - across) + two * across;
                    let lower = three * (1.0 - across) + four * across;
                    (upper * (1.0 - down) + lower * down + 0.5).min(255.0) as u8
                }));
            }
        });
        image
    }
}

/// 模様の見出し。
struct Header<'a> {
    mode: ColorMode,
    id: &'a [u8],
    palette: Vec<u8>,
}

impl<'a> Header<'a> {
    fn read(reader: &mut Reader<'a>) -> io::Result<Self> {
        if reader.long()? != 1 {
            return Err(invalid("模様の版が不明です"));
        }
        let mode = ColorMode::new(reader.long()? as u16)?;
        reader.take(4)?;
        reader.units()?;
        let length = reader.byte()?;
        let id = reader.take(length.into())?;
        let mut palette = Vec::new();
        if mode == ColorMode::Indexed {
            // 赤、緑、青の順に並べ直す。
            let colors = reader.take(768 + 4)?;
            palette.extend((0..3).flat_map(|channel| colors[channel..768].iter().step_by(3)));
        }
        Ok(Self { mode, id, palette })
    }
}

impl Psd {
    fn pattern(&self, id: &str) -> Option<Bitmap> {
        let blocks = [b"Patt", b"Pat2", b"Pat3"].into_iter();
        for content in blocks.filter_map(|key| self.document_block(key)) {
            let mut reader = Reader::new(content);
            while let Ok(length @ 1..) = reader.length(false) {
                let Ok(mut pattern) = reader.section(length) else {
                    break;
                };
                let header = Header::read(&mut pattern);
                if let Ok(header) = header.as_ref()
                    && header.id == id.as_bytes()
                {
                    return self.read_pattern(header, &mut pattern).ok();
                }
                let _ = reader.take(length.next_multiple_of(4) - length);
            }
        }
        None
    }

    fn read_pattern(&self, header: &Header, reader: &mut Reader) -> io::Result<Bitmap> {
        /// 種類と圧縮方法の前にある、使わない情報の長さ。
        const UNUSED: usize = 20;
        if reader.long()? != 3 {
            return Err(invalid("模様の画像の版が不明です"));
        }
        let length = reader.length(false)?;
        let mut reader = reader.section(length)?;
        let area = area(&mut reader)?;
        if area.is_empty() {
            return Err(invalid("模様に大きさがありません"));
        }
        let mut planes = Vec::new();
        // 色のほかに、マスクと不透明度の分がある。
        for _ in 0..reader.long()?.saturating_add(2).min(64) {
            if reader.long().unwrap_or(0) == 0 {
                continue;
            }
            let length = reader.length(false)?;
            if length == 0 {
                continue;
            }
            let mut channel = reader.section(length)?;
            channel.take(UNUSED)?;
            let depth = channel.short()?;
            // レイヤーの画素と同じ形にする。
            let content = [&[0, channel.byte()?], channel.rest()].concat();
            let mut shape = self.shape_of(area)?;
            (shape.depth, shape.is_large) = (depth, false);
            planes.extend(shape.read(&mut Reader::new(&content), 1)?);
        }
        let colors = header.mode.colors();
        if planes.len() < colors {
            return Err(invalid("模様の色が足りません"));
        }
        let (colors, rest) = planes.split_at(colors);
        let colors: Vec<&[u8]> = colors.iter().map(Vec::as_slice).collect();
        let count = colors[0].len();
        let alpha = rest.first().map(Vec::as_slice);
        let pixels = to_pixels(header.mode, &header.palette, &colors, alpha, count);
        Ok(Bitmap::from_pixels(area.width(), area.height(), pixels))
    }
}
