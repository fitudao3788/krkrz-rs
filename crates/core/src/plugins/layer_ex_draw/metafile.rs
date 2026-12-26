//! 描画の記録を、GDI+ のメタファイル (EMF+) として読み書きする。

use std::{collections::HashMap, io, sync::Arc};

use krkrz_graphics::{
    Bitmap, Rect,
    load::{encode_png, load},
};
use tiny_skia::{FillRule, Path, PathBuilder, PathSegment, Rect as Area, Transform};

use super::{
    brush::Brush,
    canvas::{Command, Paint, draw_paint, floor},
    pen::Pen,
    reader::Reader,
};

const VERSION: u32 = 0xdbc0_1002;
const SIGNATURE: &[u8] = b"EMF+";
const DPI: u32 = 96;

const EMF_HEADER: u32 = 1;
const EMF_END: u32 = 14;
const EMF_COMMENT: u32 = 70;

const HEADER: u16 = 0x4001;
const END: u16 = 0x4002;
const OBJECT: u16 = 0x4008;
const CLEAR: u16 = 0x4009;
const FILL_RECTS: u16 = 0x400a;
const DRAW_RECTS: u16 = 0x400b;
const FILL_POLYGON: u16 = 0x400c;
const DRAW_LINES: u16 = 0x400d;
const FILL_ELLIPSE: u16 = 0x400e;
const DRAW_ELLIPSE: u16 = 0x400f;
const FILL_PATH: u16 = 0x4014;
const DRAW_PATH: u16 = 0x4015;
const DRAW_IMAGE: u16 = 0x401a;
const DRAW_IMAGE_POINTS: u16 = 0x401b;
const SAVE: u16 = 0x4025;
const RESTORE: u16 = 0x4026;
const SET_TRANSFORM: u16 = 0x402a;
const RESET_TRANSFORM: u16 = 0x402b;
const MULTIPLY_TRANSFORM: u16 = 0x402c;
const TRANSLATE_TRANSFORM: u16 = 0x402d;
const SCALE_TRANSFORM: u16 = 0x402e;
const ROTATE_TRANSFORM: u16 = 0x402f;
const SMOOTHING: u16 = 0x401e;

/// 色の番号ではなく、色そのものを書く。線では、終わりと始まりをつなぐ印を兼ねる。
const HAS_COLOR: u16 = 0x8000;
/// 座標が 16 ビットの整数で書かれている。
const IS_COMPRESSED: u16 = 0x4000;
/// 変形を後ろから掛ける。線では、図形を閉じる。
const IS_APPENDED: u16 = 0x2000;
const IS_WINDING: u32 = 0x2000;

const OBJECT_BRUSH: u16 = 1;
const OBJECT_PEN: u16 = 2;
const OBJECT_PATH: u16 = 3;
const OBJECT_IMAGE: u16 = 5;

const PIXEL_UNIT: u32 = 2;
/// 青緑赤と不透明度を 1 バイトずつ並べた形式。
const FORMAT_ARGB: u32 = 0x0026_200a;
/// 不透明度を色に掛けてあるもの。
const FORMAT_PREMULTIPLIED: u32 = 0x000e_200b;
const FORMAT_RGB: u32 = 0x0002_2009;
const FORMAT_RGB24: u32 = 0x0002_1808;

const POINT_LINE: u8 = 1;
const POINT_CURVE: u8 = 3;
const POINT_CLOSES: u8 = 0x80;

fn put_words(bytes: &mut Vec<u8>, words: &[u32]) {
    bytes.extend(words.iter().flat_map(|word| word.to_le_bytes()));
}

fn put_numbers(bytes: &mut Vec<u8>, numbers: &[f32]) {
    bytes.extend(numbers.iter().flat_map(|number| number.to_le_bytes()));
}

fn put_record(records: &mut Vec<u8>, kind: u16, flags: u16, mut data: Vec<u8>) {
    data.resize(data.len().next_multiple_of(4), 0);
    records.extend(kind.to_le_bytes());
    records.extend(flags.to_le_bytes());
    put_words(records, &[data.len() as u32 + 12, data.len() as u32]);
    records.extend(data);
}

fn elements(transform: Transform) -> [f32; 6] {
    let Transform {
        sx,
        ky,
        kx,
        sy,
        tx,
        ty,
    } = transform;
    [sx, ky, kx, sy, tx, ty]
}

fn put_path(records: &mut Vec<u8>, path: &Path, rule: FillRule) {
    let mut points = Vec::new();
    let mut kinds: Vec<u8> = Vec::new();
    let last = std::cell::Cell::new(tiny_skia::Point::zero());
    for segment in path.segments() {
        let mut add = |kind: u8, point: tiny_skia::Point| {
            points.extend([point.x, point.y]);
            kinds.push(kind);
            last.set(point);
        };
        match segment {
            PathSegment::MoveTo(point) => add(0, point),
            PathSegment::LineTo(point) => add(POINT_LINE, point),
            PathSegment::QuadTo(control, end) => {
                let start = last.get();
                let toward = |from: tiny_skia::Point| {
                    tiny_skia::Point::from_xy(
                        from.x + (control.x - from.x) * 2.0 / 3.0,
                        from.y + (control.y - from.y) * 2.0 / 3.0,
                    )
                };
                for point in [toward(start), toward(end), end] {
                    add(POINT_CURVE, point);
                }
            }
            PathSegment::CubicTo(first, second, end) => {
                for point in [first, second, end] {
                    add(POINT_CURVE, point);
                }
            }
            PathSegment::Close => {
                if let Some(kind) = kinds.last_mut() {
                    *kind |= POINT_CLOSES;
                }
            }
        }
    }
    let flags = if rule == FillRule::Winding { IS_WINDING } else { 0 };
    let mut data = Vec::new();
    put_words(&mut data, &[VERSION, kinds.len() as u32, flags]);
    put_numbers(&mut data, &points);
    data.extend(kinds);
    put_record(records, OBJECT, OBJECT_PATH << 8, data);
}

fn put_image(records: &mut Vec<u8>, image: &Bitmap, from: Rect, corners: [(f64, f64); 3]) -> io::Result<()> {
    const BITMAP: u32 = 1;
    const ENCODED: u32 = 1;
    /// `ImageAttributes` を使わない。
    const NO_ATTRIBUTES: u32 = 0xffff_ffff;
    let mut data = Vec::new();
    put_words(&mut data, &[VERSION, BITMAP, 0, 0, 0, 0, ENCODED]);
    data.extend(encode_png(image, true)?);
    put_record(records, OBJECT, OBJECT_IMAGE << 8 | 1, data);
    let mut data = Vec::new();
    put_words(&mut data, &[NO_ATTRIBUTES, PIXEL_UNIT]);
    put_numbers(
        &mut data,
        &[from.left, from.top, from.width(), from.height()].map(|value| value as f32),
    );
    put_words(&mut data, &[corners.len() as u32]);
    put_numbers(&mut data, &corners.map(|(x, y)| [x as f32, y as f32]).concat());
    put_record(records, DRAW_IMAGE_POINTS, 1, data);
    Ok(())
}

fn joined(last: Option<Rect>, area: Rect) -> Option<Rect> {
    Some(last.map_or(area, |last| last.union(&area)))
}

/// 単色でない塗りは画像に、ペンの線は塗りつぶしに直して書く。
pub fn encode(commands: &[Command]) -> io::Result<Vec<u8>> {
    let mut records = Vec::new();
    let mut header = Vec::new();
    put_words(&mut header, &[VERSION, 1, DPI, DPI]);
    put_record(&mut records, HEADER, 0, header);
    const ANTI_ALIAS: u16 = 4;
    const IS_ANTI_ALIASED: u16 = 1;
    put_record(
        &mut records,
        SMOOTHING,
        ANTI_ALIAS << 1 | IS_ANTI_ALIASED,
        Vec::new(),
    );
    let mut drawn = None;
    let put_transform = |records: &mut Vec<u8>, transform: Transform| {
        let mut data = Vec::new();
        put_numbers(&mut data, &elements(transform));
        put_record(records, SET_TRANSFORM, 0, data);
    };
    for command in commands {
        match command {
            Command::Clear(color) => put_record(&mut records, CLEAR, 0, color.to_le_bytes().to_vec()),
            Command::Image {
                image,
                from,
                corners,
                transform,
            } => {
                put_transform(&mut records, *transform);
                put_image(&mut records, image, *from, *corners)?;
                let mut points = corners.map(|(x, y)| tiny_skia::Point::from_xy(x as f32, y as f32));
                transform.map_points(&mut points);
                let [a, b, c] = points;
                for point in [a, b, c, b + c - a] {
                    drawn = joined(drawn, floor([point.x, point.y, point.x, point.y]));
                }
            }
            Command::Shape {
                path,
                paints,
                rule,
                transform,
            } => {
                for paint in paints {
                    let own = transform.pre_translate(paint.offset.0, paint.offset.1);
                    let (outline, rule) = match &paint.pen {
                        Some(pen) => (pen.outline(path), FillRule::Winding),
                        None => (Some(path.clone()), *rule),
                    };
                    let Some(outline) = outline else { continue };
                    let Some(bounds) = outline.clone().transform(own).map(|path| path.bounds()) else {
                        continue;
                    };
                    let area = floor([bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]);
                    drawn = joined(drawn, area);
                    let is_inset = paint.pen.as_ref().is_some_and(|pen| pen.is_inset);
                    if let Brush::Solid(color) = paint.brush
                        && !is_inset
                    {
                        put_transform(&mut records, own);
                        put_path(&mut records, &outline, rule);
                        let color = color.to_le_bytes().to_vec();
                        put_record(&mut records, FILL_PATH, HAS_COLOR, color);
                        continue;
                    }
                    let mut image = Bitmap::new(area.width().max(1), area.height().max(1), 0);
                    let moved = transform.post_translate(-area.left as f32, -area.top as f32);
                    let from = image.bounds();
                    draw_paint(&mut image, from, path, paint, rule, moved, true);
                    put_transform(&mut records, Transform::identity());
                    let (left, top) = (f64::from(area.left), f64::from(area.top));
                    let (right, bottom) = (left + f64::from(from.width()), top + f64::from(from.height()));
                    let corners = [(left, top), (right, top), (left, bottom)];
                    put_image(&mut records, &image, from, corners)?;
                }
            }
        }
    }
    put_record(&mut records, END, 0, Vec::new());
    Ok(contained(&records, drawn.unwrap_or_default()))
}

/// EMF の入れ物に入れる。
fn contained(records: &[u8], area: Rect) -> Vec<u8> {
    const DEVICE_PIXELS: [u32; 2] = [1920, 1080];
    let millimeters = DEVICE_PIXELS.map(|length| length * 254 / 10 / DPI);
    // 0.01 mm 単位。
    let frame = |value: i32, axis: usize| {
        (i64::from(value) * i64::from(millimeters[axis]) * 100 / i64::from(DEVICE_PIXELS[axis])) as u32
    };
    let comment_size = (records.len() + SIGNATURE.len()) as u32;
    let mut bytes = Vec::new();
    put_words(&mut bytes, &[EMF_HEADER, 88]);
    put_words(
        &mut bytes,
        &[area.left, area.top, area.right - 1, area.bottom - 1].map(|value| value as u32),
    );
    put_words(
        &mut bytes,
        &[
            frame(area.left, 0),
            frame(area.top, 1),
            frame(area.right, 0),
            frame(area.bottom, 1),
        ],
    );
    bytes.extend(b" EMF");
    let total = 88 + 12 + comment_size + 20;
    put_words(&mut bytes, &[0x1_0000, total, 3, 1, 0, 0, 0]);
    put_words(&mut bytes, &DEVICE_PIXELS);
    put_words(&mut bytes, &millimeters);
    put_words(&mut bytes, &[EMF_COMMENT, 12 + comment_size, comment_size]);
    bytes.extend(SIGNATURE);
    bytes.extend(records);
    put_words(&mut bytes, &[EMF_END, 20, 0, 16, 20]);
    bytes
}

impl Reader<'_> {
    /// 座標の成分。
    fn coordinate(&mut self, is_compressed: bool) -> Option<f32> {
        if is_compressed {
            Some(i16::from_le_bytes(self.bytes(2)?.try_into().ok()?).into())
        } else {
            self.number()
        }
    }

    fn point(&mut self, is_compressed: bool) -> Option<[f32; 2]> {
        Some([self.coordinate(is_compressed)?, self.coordinate(is_compressed)?])
    }

    fn points(&mut self, count: u32, is_compressed: bool) -> Option<Vec<[f32; 2]>> {
        (0..count).map(|_| self.point(is_compressed)).collect()
    }

    fn area(&mut self, is_compressed: bool) -> Option<Area> {
        let [x, y] = self.point(is_compressed)?;
        let [width, height] = self.point(is_compressed)?;
        Area::from_xywh(x, y, width, height)
    }

    fn transform(&mut self) -> Option<Transform> {
        let [a, b, c, d, e, f] = self.numbers()?;
        Some(Transform::from_row(a, b, c, d, e, f))
    }

    fn real_list(&mut self) -> Option<Vec<f32>> {
        (0..self.word()?).map(|_| self.number()).collect()
    }

    fn brush(&mut self) -> Option<Brush> {
        self.word()?;
        match self.word()? {
            0 => Some(Brush::Solid(self.word()?)),
            1 => Some(Brush::Hatch {
                style: self.word()?.into(),
                colors: [self.word()?, self.word()?],
            }),
            2 => {
                let flags = self.word()?;
                let wrap = self.word()?;
                if flags & 2 != 0 {
                    self.transform()?;
                }
                Some(Brush::texture(Arc::new(self.image()?), wrap.into()))
            }
            4 => {
                let flags = self.word()?;
                let wrap = self.word()?;
                let [x, y, width, height] = self.numbers()?;
                let colors = [self.word()?, self.word()?];
                self.bytes(8)?;
                let transform = if flags & 2 != 0 {
                    self.transform()?
                } else {
                    Transform::identity()
                };
                let middle = y + height / 2.0;
                let mut ends = [(x, middle), (x + width, middle)].map(tiny_skia::Point::from);
                transform.map_points(&mut ends);
                Some(Brush::between(
                    ends.map(|end| [end.x, end.y]),
                    colors,
                    wrap.into(),
                ))
            }
            _ => None,
        }
    }

    fn pen(&mut self) -> Option<(Pen, Brush)> {
        self.word()?;
        self.word()?;
        let flags = self.word()?;
        self.word()?;
        let mut pen = Pen::with_width(self.number()?);
        let has = |bit: u32| flags & 1 << bit != 0;
        if has(0) {
            self.transform()?;
        }
        let caps = [
            if has(1) { self.word()? } else { 0 },
            if has(2) { self.word()? } else { 0 },
        ];
        let join = if has(3) { self.word()? } else { 0 };
        let miter = if has(4) { self.number()? } else { 10.0 };
        pen.set_shape(caps.map(i64::from), join.into(), miter);
        let style = if has(5) { self.word()? } else { 0 };
        if has(6) {
            self.word()?;
        }
        let offset = if has(7) { self.number()? } else { 0.0 };
        let lengths = if has(8) { self.real_list()? } else { Vec::new() };
        pen.set_dash(style.into(), lengths, offset);
        if has(9) {
            pen.is_inset = self.word()? == 1;
        }
        if has(10) {
            self.real_list()?;
        }
        for bit in [11, 12] {
            if has(bit) {
                let length = self.word()?;
                self.bytes(length as usize)?;
            }
        }
        Some((pen, self.brush()?))
    }

    fn path(&mut self) -> Option<(Path, FillRule)> {
        self.word()?;
        let count = self.word()?;
        let flags = self.word()?;
        let points = self.points(count, flags & u32::from(IS_COMPRESSED) != 0)?;
        let kinds = self.bytes(count as usize)?;
        let mut builder = PathBuilder::new();
        let mut index = 0;
        while let (Some([x, y]), Some(kind)) = (points.get(index), kinds.get(index)) {
            let mut last = *kind;
            match kind & 7 {
                0 => builder.move_to(*x, *y),
                POINT_CURVE => {
                    let ([x2, y2], [x3, y3]) = (points.get(index + 1)?, points.get(index + 2)?);
                    builder.cubic_to(*x, *y, *x2, *y2, *x3, *y3);
                    index += 2;
                    last = kinds[index];
                }
                _ => builder.line_to(*x, *y),
            }
            if last & POINT_CLOSES != 0 {
                builder.close();
            }
            index += 1;
        }
        let is_winding = flags & IS_WINDING != 0;
        Some((
            builder.finish()?,
            if is_winding {
                FillRule::Winding
            } else {
                FillRule::EvenOdd
            },
        ))
    }

    fn image(&mut self) -> Option<Bitmap> {
        self.word()?;
        const BITMAP: u32 = 1;
        if self.word()? != BITMAP {
            return None;
        }
        let [width, height, stride, format, is_encoded] = [
            self.word()?,
            self.word()?,
            self.word()?,
            self.word()?,
            self.word()?,
        ];
        if is_encoded != 0 {
            return load(self.0).ok().map(|picture| picture.bitmap);
        }
        let (width, height) = (i32::try_from(width).ok()?, i32::try_from(height).ok()?);
        let size = if format == FORMAT_RGB24 { 3 } else { 4 };
        let is_known = [FORMAT_ARGB, FORMAT_PREMULTIPLIED, FORMAT_RGB, FORMAT_RGB24].contains(&format);
        let needed = (stride as usize).checked_mul(height as usize)?;
        if !is_known || self.0.len() < needed || (stride as usize) < width as usize * size {
            return None;
        }
        let mut image = Bitmap::new(width, height, 0);
        for (y, line) in self
            .0
            .chunks_exact(stride as usize)
            .take(height as usize)
            .enumerate()
        {
            for (x, pixel) in line.chunks_exact(size).take(width as usize).enumerate() {
                let alpha = if format == FORMAT_ARGB || format == FORMAT_PREMULTIPLIED {
                    pixel[3]
                } else {
                    255
                };
                let color = [pixel[0], pixel[1], pixel[2]].map(|value| match (format, alpha) {
                    (FORMAT_PREMULTIPLIED, 1..) => (u32::from(value) * 255 / u32::from(alpha)).min(255) as u8,
                    _ => value,
                });
                let color = u32::from_le_bytes([color[0], color[1], color[2], alpha]);
                image.set(x as i32, y as i32, color);
            }
        }
        Some(image)
    }
}

#[derive(Default)]
struct Player {
    brushes: HashMap<u8, Brush>,
    pens: HashMap<u8, (Pen, Brush)>,
    paths: HashMap<u8, (Path, FillRule)>,
    images: HashMap<u8, Bitmap>,
    /// 複数の記録に分けて書かれている途中のもの。
    partial: Vec<u8>,
    transform: Transform,
    saved: HashMap<u32, Transform>,
    commands: Vec<Command>,
}

impl Player {
    fn shape(&mut self, path: Option<Path>, rule: FillRule, brush: Brush, pen: Option<Pen>) {
        let Some(path) = path else { return };
        self.commands.push(Command::Shape {
            path,
            paints: vec![Paint {
                brush,
                pen,
                offset: (0.0, 0.0),
            }],
            rule,
            transform: self.transform,
        });
    }

    fn brush(&self, flags: u16, value: u32) -> Option<Brush> {
        if flags & HAS_COLOR != 0 {
            Some(Brush::Solid(value))
        } else {
            self.brushes.get(&(value as u8)).cloned()
        }
    }

    fn draw(&mut self, path: Option<Path>, pen: u8) -> Option<()> {
        let (pen, brush) = self.pens.get(&pen)?.clone();
        self.shape(path, FillRule::Winding, brush, Some(pen));
        Some(())
    }

    fn change_transform(&mut self, flags: u16, change: Transform) {
        self.transform = if flags & IS_APPENDED != 0 {
            self.transform.post_concat(change)
        } else {
            self.transform.pre_concat(change)
        };
    }

    fn keep_object(&mut self, flags: u16, bytes: &[u8]) -> Option<()> {
        let id = flags as u8;
        let mut reader = Reader(bytes);
        match flags >> 8 & 0x7f {
            OBJECT_BRUSH => drop(self.brushes.insert(id, reader.brush()?)),
            OBJECT_PEN => drop(self.pens.insert(id, reader.pen()?)),
            OBJECT_PATH => drop(self.paths.insert(id, reader.path()?)),
            OBJECT_IMAGE => drop(self.images.insert(id, reader.image()?)),
            _ => {}
        }
        Some(())
    }

    fn object(&mut self, flags: u16, data: &[u8]) -> Option<()> {
        const CONTINUES: u16 = 0x8000;
        if flags & CONTINUES == 0 {
            return self.keep_object(flags, data);
        }
        let (total, part) = data.split_at_checked(4)?;
        let total = u32::from_le_bytes(total.try_into().ok()?) as usize;
        self.partial.extend(part);
        if self.partial.len() < total {
            return Some(());
        }
        let whole = std::mem::take(&mut self.partial);
        self.keep_object(flags & !CONTINUES, &whole)
    }

    fn image(&mut self, id: u8, from: [f32; 4], corners: [[f32; 2]; 3]) -> Option<()> {
        let [x, y, width, height] = from;
        self.commands.push(Command::Image {
            image: self.images.get(&id)?.clone(),
            from: floor([x, y, x + width, y + height]),
            corners: corners.map(|[x, y]| (x.into(), y.into())),
            transform: self.transform,
        });
        Some(())
    }

    /// 知らない記録は飛ばす。中身が足りなければ `None`。
    fn play(&mut self, kind: u16, flags: u16, data: &[u8]) -> Option<()> {
        let mut reader = Reader(data);
        let is_compressed = flags & IS_COMPRESSED != 0;
        let id = flags as u8;
        match kind {
            OBJECT => return self.object(flags, data),
            CLEAR => {
                self.commands.clear();
                self.commands.push(Command::Clear(reader.word()?));
            }
            FILL_PATH => {
                let brush = self.brush(flags, reader.word()?)?;
                let (path, rule) = self.paths.get(&id)?.clone();
                self.shape(Some(path), rule, brush, None);
            }
            DRAW_PATH => {
                let path = self.paths.get(&id)?.0.clone();
                self.draw(Some(path), reader.word()? as u8)?;
            }
            FILL_RECTS | DRAW_RECTS => {
                let brush = (kind == FILL_RECTS).then(|| reader.word()).flatten();
                for _ in 0..reader.word()? {
                    let path = PathBuilder::from_rect(reader.area(is_compressed)?);
                    match brush {
                        Some(brush) => {
                            self.shape(Some(path), FillRule::EvenOdd, self.brush(flags, brush)?, None);
                        }
                        None => self.draw(Some(path), id)?,
                    }
                }
            }
            FILL_ELLIPSE => {
                let brush = self.brush(flags, reader.word()?)?;
                let path = PathBuilder::from_oval(reader.area(is_compressed)?);
                self.shape(path, FillRule::EvenOdd, brush, None);
            }
            DRAW_ELLIPSE => self.draw(PathBuilder::from_oval(reader.area(is_compressed)?), id)?,
            FILL_POLYGON | DRAW_LINES => {
                let brush = (kind == FILL_POLYGON).then(|| reader.word()).flatten();
                let count = reader.word()?;
                let mut builder = PathBuilder::new();
                let closes = brush.is_some() || flags & IS_APPENDED != 0;
                super::shape::add_lines(&mut builder, &reader.points(count, is_compressed)?, closes);
                match brush {
                    Some(brush) => {
                        self.shape(
                            builder.finish(),
                            FillRule::EvenOdd,
                            self.brush(flags, brush)?,
                            None,
                        );
                    }
                    None => self.draw(builder.finish(), id)?,
                }
            }
            DRAW_IMAGE | DRAW_IMAGE_POINTS => {
                reader.bytes(8)?;
                let from = reader.numbers()?;
                let corners = if kind == DRAW_IMAGE {
                    let area = reader.area(is_compressed)?;
                    [
                        [area.left(), area.top()],
                        [area.right(), area.top()],
                        [area.left(), area.bottom()],
                    ]
                } else {
                    let count = reader.word()?;
                    reader.points(count, is_compressed)?.try_into().ok()?
                };
                self.image(id, from, corners)?;
            }
            SAVE => drop(self.saved.insert(reader.word()?, self.transform)),
            RESTORE => self.transform = *self.saved.get(&reader.word()?)?,
            SET_TRANSFORM => self.transform = reader.transform()?,
            RESET_TRANSFORM => self.transform = Transform::identity(),
            MULTIPLY_TRANSFORM => self.change_transform(flags, reader.transform()?),
            TRANSLATE_TRANSFORM => {
                let [x, y] = reader.numbers()?;
                self.change_transform(flags, Transform::from_translate(x, y));
            }
            SCALE_TRANSFORM => {
                let [x, y] = reader.numbers()?;
                self.change_transform(flags, Transform::from_scale(x, y));
            }
            ROTATE_TRANSFORM => {
                let angle = reader.number()?;
                self.change_transform(flags, Transform::from_rotate(angle));
            }
            _ => {}
        }
        Some(())
    }
}

/// EMF+ の描画を取り出す。EMF+ でなければ `None`。
pub fn decode(bytes: &[u8]) -> Option<Vec<Command>> {
    let mut reader = Reader(bytes);
    let mut records = Vec::new();
    while let Some(kind) = reader.word() {
        let size = (reader.word()? as usize).checked_sub(8)?;
        let content = reader.bytes(size)?;
        if kind == EMF_COMMENT {
            let mut content = Reader(content);
            let length = content.word()? as usize;
            let content = content.bytes(length)?;
            records.extend(content.strip_prefix(SIGNATURE).unwrap_or_default());
        }
        if kind == EMF_END {
            break;
        }
    }
    if records.is_empty() {
        return None;
    }
    let mut player = Player::default();
    let mut reader = Reader(&records);
    while let Some(head) = reader.word() {
        let size = reader.word()? as usize;
        let length = reader.word()? as usize;
        let data = reader.bytes(size.checked_sub(12)?)?;
        // 読めない記録があっても、ほかの記録は使う。
        let _ = player.play(head as u16, (head >> 16) as u16, data.get(..length)?);
    }
    Some(player.commands)
}
