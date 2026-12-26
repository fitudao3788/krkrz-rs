//! OpenType / TrueType フォント。

use std::{
    cell::{OnceCell, RefCell},
    collections::HashMap,
    io,
    rc::Rc,
    sync::Arc,
};

use ab_glyph_rasterizer::{Point, Rasterizer, point};
use krkrz_graphics::Mask;
use skrifa::{
    DrawMemory, PathSink,
    font::glyph::outline::{DrawOptions, PathContourStart},
};

use super::{FontSpec, Glyph, summary::summarize};
use crate::storage::ReadSeek;

/// 指定されたフォントがないときに、代わりに使うもの。
const FALLBACKS: &[&str] = &[
    "ＭＳ Ｐゴシック",
    "MS PGothic",
    "Yu Gothic",
    "Meiryo",
    "Hiragino Kaku Gothic ProN",
    "Hiragino Sans",
    "Noto Sans CJK JP",
    "Noto Sans JP",
    "IPAPGothic",
];

/// 斜体の傾き。
const SLANT: f32 = 0x366a as f32 / 0x10000 as f32;

pub struct Face {
    font: skrifa::Font,
    units: f32,
    ascender: i32,
    /// 行の上端と下端の、基準線からの高さ。
    line: (i32, i32),
    underline: (i32, i32),
}

/// フォントファイルの中身を読む処理。
pub type LoadFont = Box<dyn Fn() -> io::Result<Vec<u8>>>;

#[derive(Default)]
pub struct Faces {
    added: RefCell<fontdb::Database>,
    /// ファイル名でもフォントを指定できる。
    files: RefCell<HashMap<String, fontdb::ID>>,
    /// `added` には字形を入れていないフォント。大きいので、使うときに読む。
    unread: RefCell<HashMap<fontdb::ID, LoadFont>>,
    installed: OnceCell<fontdb::Database>,
    opened: RefCell<HashMap<String, Option<Rc<Face>>>>,
}

fn open(database: &fontdb::Database, id: fontdb::ID) -> Option<Rc<Face>> {
    database
        .with_face_data(id, |bytes, index| Face::new(bytes.to_vec(), index))?
        .map(Rc::new)
}

fn query(database: &fontdb::Database, name: &str) -> Option<fontdb::ID> {
    database
        .query(&fontdb::Query {
            families: &[fontdb::Family::Name(name)],
            ..Default::default()
        })
        .or_else(|| query_with_style(database, name))
}

fn query_bold(database: &fontdb::Database, name: &str) -> Option<fontdb::ID> {
    let id = database.query(&fontdb::Query {
        families: &[fontdb::Family::Name(name)],
        weight: fontdb::Weight::BOLD,
        ..Default::default()
    })?;
    // 近い太さのものが返るので、太字かどうかを確かめる。
    let is_bold = database.face(id)?.weight >= fontdb::Weight::SEMIBOLD;
    is_bold.then_some(id)
}

/// `源ノ角ゴシック JP Bold` のように、太さなどまで含む名前で探す。Windows ではこれも書体の名前になる。
fn query_with_style(database: &fontdb::Database, name: &str) -> Option<fontdb::ID> {
    let mut related = database.faces().filter(|face| {
        face.families
            .iter()
            .any(|(family, _)| name.starts_with(family.as_str()))
    });
    let has_name = |id| {
        database.with_face_data(id, |bytes, index| {
            windows_names(bytes, index).iter().any(|known| known == name)
        })
    };
    related
        .find(|face| has_name(face.id) == Some(true))
        .map(|face| face.id)
}

/// `name` という表にある、Windows 用の書体名と完全な名前。
fn windows_names(bytes: &[u8], index: u32) -> Vec<String> {
    const WINDOWS: u16 = 3;
    const FAMILY: u16 = 1;
    const FULL_NAME: u16 = 4;
    let Some(table) = table(bytes, index, b"name") else {
        return Vec::new();
    };
    let u16 = |offset: usize| {
        table
            .get(offset..offset + 2)
            .map_or(0, |bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
    };
    let texts = usize::from(u16(4));
    let records = (0..usize::from(u16(2))).map(|record| 6 + record * 12);
    let records =
        records.filter(|record| u16(*record) == WINDOWS && [FAMILY, FULL_NAME].contains(&u16(record + 6)));
    let text = |record: usize| {
        let start = texts + usize::from(u16(record + 10));
        let units: Vec<_> = (0..usize::from(u16(record + 8)) / 2)
            .map(|unit| u16(start + unit * 2))
            .collect();
        String::from_utf16_lossy(&units)
    };
    records.map(text).collect()
}

/// 選んでもらうフォントを絞る条件。
#[derive(Clone, Copy, Default)]
pub struct Filter {
    pub is_fixed_pitch: bool,
    pub is_japanese: bool,
}

impl Filter {
    /// `fsfFixedPitch` などの値を読む。
    pub fn from_flags(flags: i64) -> Self {
        Self {
            is_fixed_pitch: flags & 1 != 0,
            is_japanese: flags & 2 != 0,
        }
    }
}

/// 日本語の文字集合に対応していると、フォント自身が示しているかどうか。
fn has_japanese(bytes: &[u8], index: u32) -> bool {
    const CODE_PAGES: usize = 78;
    const SHIFT_JIS: u32 = 1 << 17;
    table(bytes, index, b"OS/2")
        .and_then(|table| table.get(CODE_PAGES..CODE_PAGES + 4))
        .is_some_and(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) & SHIFT_JIS != 0)
}

fn family_names(database: &fontdb::Database) -> impl Iterator<Item = String> {
    database
        .faces()
        .flat_map(|face| face.families.iter().map(|(name, _)| name.clone()))
}

#[cfg(not(target_os = "android"))]
fn load_installed() -> fontdb::Database {
    let mut database = fontdb::Database::new();
    database.load_system_fonts();
    database
}

/// Android には数百のフォントがあるが、日本語用は限られている。
#[cfg(target_os = "android")]
fn load_installed() -> fontdb::Database {
    let mut database = fontdb::Database::new();
    if database
        .load_font_file("/system/fonts/NotoSansCJK-Regular.ttc")
        .is_err()
    {
        database.load_fonts_dir("/system/fonts");
    }
    database
}

impl Faces {
    pub fn add(&self, file_name: &str, file: &mut dyn ReadSeek, load: LoadFont) -> io::Result<Vec<String>> {
        let summary = summarize(file);
        let is_whole = summary.is_none();
        let bytes = summary.map_or_else(&load, Ok)?;
        self.opened.borrow_mut().clear();
        let mut added = self.added.borrow_mut();
        let ids = added.load_font_source(fontdb::Source::Binary(Arc::new(bytes)));
        if let Some(&id) = ids.first() {
            self.files.borrow_mut().insert(file_name.to_lowercase(), id);
            if !is_whole {
                self.unread.borrow_mut().insert(id, load);
            }
        }
        Ok(ids
            .iter()
            .filter_map(|&id| added.face(id))
            .flat_map(|face| face.families.iter().map(|(name, _)| name.clone()))
            .collect())
    }

    fn open_added(&self, database: &fontdb::Database, id: fontdb::ID) -> Option<Rc<Face>> {
        match self.unread.borrow().get(&id) {
            Some(load) => Face::new(load().ok()?, 0).map(Rc::new),
            None => open(database, id),
        }
    }

    fn installed(&self) -> &fontdb::Database {
        self.installed.get_or_init(load_installed)
    }

    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = family_names(&self.added.borrow())
            .chain(family_names(self.installed()))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    pub fn names_for(&self, filter: Filter) -> Vec<String> {
        let accepts = |database: &fontdb::Database, face: &fontdb::FaceInfo| {
            (!filter.is_fixed_pitch || face.monospaced)
                && (!filter.is_japanese || database.with_face_data(face.id, has_japanese).unwrap_or(false))
        };
        let names = |database: &fontdb::Database| -> Vec<String> {
            let faces = database.faces().filter(|face| accepts(database, face));
            faces
                .filter_map(|face| {
                    let japanese = |(_, language): &&(String, fontdb::Language)| {
                        *language == fontdb::Language::Japanese_Japan
                    };
                    let name = face.families.iter().find(japanese).or(face.families.first());
                    name.map(|(name, _)| name.clone())
                })
                .collect()
        };
        let mut names = [names(&self.added.borrow()), names(self.installed())].concat();
        names.sort();
        names.dedup();
        names
    }

    pub fn find(&self, name: &str) -> Option<Rc<Face>> {
        // `@` は縦書き用の字形を選ぶ印。
        let name = name.trim_start_matches('@');
        if name.is_empty() {
            return None;
        }
        if let Some(face) = self.opened.borrow().get(name) {
            return face.clone();
        }
        let id = self.files.borrow().get(&name.to_lowercase()).copied();
        let added = self.added.borrow();
        let face = id
            .or_else(|| query(&added, name))
            .and_then(|id| self.open_added(&added, id))
            .or_else(|| query(self.installed(), name).and_then(|id| open(self.installed(), id)));
        self.opened.borrow_mut().insert(name.into(), face.clone());
        face
    }

    /// `name` の書体に太字専用のものがあれば返す。
    pub fn find_bold(&self, name: &str) -> Option<Rc<Face>> {
        let name = name.trim_start_matches('@');
        let added = self.added.borrow();
        if let Some(id) = query_bold(&added, name) {
            return self.open_added(&added, id);
        }
        query_bold(self.installed(), name).and_then(|id| open(self.installed(), id))
    }

    pub fn fallback(&self) -> Option<Rc<Face>> {
        FALLBACKS.iter().find_map(|name| self.find(name))
    }
}

/// `bytes` の中の `tag` という表。
fn table<'a>(bytes: &'a [u8], index: u32, tag: &[u8; 4]) -> Option<&'a [u8]> {
    let u32 =
        |offset: usize| Some(u32::from_be_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?) as usize);
    let start = if bytes.starts_with(b"ttcf") {
        u32(12 + index as usize * 4)?
    } else {
        0
    };
    let count = u32(start + 4)? >> 16;
    let record = (0..count)
        .map(|index| start + 12 + index * 16)
        .find(|&at| bytes.get(at..at + 4) == Some(tag))?;
    bytes.get(u32(record + 8)?..)?.get(..u32(record + 12)?)
}

fn i16_at(table: Option<&[u8]>, offset: usize) -> i32 {
    table
        .and_then(|table| table.get(offset..offset + 2))
        .map_or(0, |bytes| i32::from(i16::from_be_bytes([bytes[0], bytes[1]])))
}

impl Face {
    fn new(bytes: Vec<u8>, index: u32) -> Option<Self> {
        let post = table(&bytes, index, b"post");
        let hhea = table(&bytes, index, b"hhea");
        let line = (i16_at(hhea, 4), i16_at(hhea, 6));
        let ascender = match i16_at(table(&bytes, index, b"OS/2"), 68) {
            0 => line.0,
            ascender => ascender,
        };
        let underline = (i16_at(post, 8), i16_at(post, 10));
        let font = skrifa::Font::new(bytes, index)?;
        Some(Self {
            units: font.units_per_em() as f32,
            font,
            ascender,
            line,
            underline,
        })
    }

    fn scaled(&self, value: i32, size: i32) -> i32 {
        value * size / self.units as i32
    }

    /// 文字の上端から基準線までの距離。原作が使う GDI の `otmAscent` と同じ値。
    pub fn ascent(&self, size: i32) -> i32 {
        (self.ascender as f32 * size as f32 / self.units).round() as i32
    }

    /// 行の上端から基準線までの距離。GDI+ は、行の上端を文字の位置にする。
    pub fn line_ascent(&self, size: i32) -> i32 {
        self.scaled(self.line.0, size)
    }

    /// 行の上端から下端までの距離。
    pub fn line_bottom(&self, size: i32) -> i32 {
        self.scaled(self.line.0 - self.line.1, size)
    }

    /// 下線の位置、取り消し線の位置、線の太さ。
    pub fn lines(&self, size: i32) -> (i32, i32, i32) {
        let (position, thickness) = self.underline;
        (
            self.scaled(self.ascender - position, size)
                .min(self.line_bottom(size) - 1),
            self.scaled(self.ascender * 7 / 10, size),
            self.scaled(thickness, size).max(1),
        )
    }

    fn find(&self, code: u16) -> Option<skrifa::GlyphId> {
        self.font.charmap().map_unicode(char::from_u32(u32::from(code))?)
    }

    fn thickening(&self, spec: &FontSpec) -> f32 {
        if spec.bold {
            spec.height.abs() as f32 / 24.0
        } else {
            0.0
        }
    }

    pub fn advance(&self, code: u16, spec: &FontSpec) -> Option<i32> {
        let scale = spec.height.abs() as f32 / self.units;
        let width = self.font.glyph_metrics().h_advance(self.find(code)?) * scale;
        Some((width + self.thickening(spec)).round() as i32)
    }

    /// 太字と斜体を反映した、字形の輪郭。基準線が原点で、上が正。
    fn path(&self, id: skrifa::GlyphId, spec: &FontSpec) -> Option<Path> {
        let size = spec.height.abs();
        let mut path = Path {
            scale: size as f32 / self.units,
            contours: Vec::new(),
        };
        let options = DrawOptions {
            contour_start: PathContourStart::ScanForward,
            ..Default::default()
        };
        if let Some(outline) = self.font.outline_glyphs().get(id) {
            outline.draw(&options, DrawMemory::Scratch, &mut path).ok()?;
        }
        if spec.bold {
            path.thicken(self.thickening(spec));
        }
        if spec.italic {
            path.points_mut().for_each(|point| point.x += point.y * SLANT);
        }
        Some(path)
    }

    /// `ascent` は、文字の上端から基準線までの距離。
    pub fn glyph(&self, code: u16, spec: &FontSpec, ascent: i32, is_smooth: bool) -> Option<Glyph> {
        let id = self.find(code)?;
        let path = self.path(id, spec)?;
        let advance = (self.advance(code, spec)?, 0);
        let (shape, left, top) = path.rasterize(is_smooth);
        Some(Glyph {
            shape,
            left,
            top: ascent - top,
            advance,
        })
    }
}

#[derive(Clone, Copy)]
enum Segment {
    Line(Point),
    Quad(Point, Point),
    Cubic(Point, Point, Point),
}

impl Segment {
    fn points_mut(&mut self) -> impl Iterator<Item = &mut Point> {
        let points = match self {
            Self::Line(end) => [Some(end), None, None],
            Self::Quad(a, end) => [Some(a), Some(end), None],
            Self::Cubic(a, b, end) => [Some(a), Some(b), Some(end)],
        };
        points.into_iter().flatten()
    }
}

struct Contour {
    start: Point,
    segments: Vec<Segment>,
}

impl Contour {
    fn points_mut(&mut self) -> impl Iterator<Item = &mut Point> {
        std::iter::once(&mut self.start).chain(self.segments.iter_mut().flat_map(Segment::points_mut))
    }
}

/// 上向きを正とする、画素単位の輪郭。
struct Path {
    scale: f32,
    contours: Vec<Contour>,
}

impl Path {
    fn scaled(&self, x: f32, y: f32) -> Point {
        point(x * self.scale, y * self.scale)
    }

    fn push(&mut self, segment: Segment) {
        if let Some(contour) = self.contours.last_mut() {
            contour.segments.push(segment);
        }
    }

    fn points_mut(&mut self) -> impl Iterator<Item = &mut Point> {
        self.contours.iter_mut().flat_map(Contour::points_mut)
    }

    /// 輪郭を `strength` だけ外側に広げる。FreeType の FT_Outline_EmboldenXY に合わせ、右上に伸ばす。
    fn thicken(&mut self, strength: f32) {
        let half = strength / 2.0;
        let mut contours: Vec<Vec<Point>> = self
            .contours
            .iter_mut()
            .map(|contour| contour.points_mut().map(|point| *point).collect())
            .collect();
        let area: f32 = contours
            .iter()
            .flat_map(|points| (0..points.len()).map(|i| (points[i], points[(i + 1) % points.len()])))
            .map(|(a, b)| a.x * b.y - b.x * a.y)
            .sum();
        let side = if area > 0.0 { -1.0 } else { 1.0 };
        for points in &mut contours {
            points.dedup_by(|a, b| a == b);
        }
        for (contour, points) in self.contours.iter_mut().zip(&contours) {
            let count = points.len();
            let direction = |from: Point, to: Point| {
                let (x, y) = (to.x - from.x, to.y - from.y);
                let length = x.hypot(y).max(1e-6);
                (x / length, y / length, length)
            };
            let moved = |target: Point| {
                let Some(index) = points.iter().position(|&point| point == target) else {
                    return target;
                };
                let before = direction(points[(index + count - 1) % count], target);
                let after = direction(target, points[(index + 1) % count]);
                let along = before.0 * after.0 + before.1 * after.1;
                let mut shift = (0.0, 0.0);
                if along > -0.9375 {
                    let along = along + 1.0;
                    let turn = side * -(after.0 * before.1 - after.1 * before.0);
                    let limit = before.2.min(after.2);
                    let amount = if half * turn <= limit * along {
                        half / along
                    } else {
                        limit / turn
                    };
                    shift = (
                        -side * (before.1 + after.1) * amount,
                        side * (before.0 + after.0) * amount,
                    );
                }
                point(target.x + half + shift.0, target.y + half + shift.1)
            };
            if count >= 2 {
                contour.points_mut().for_each(|point| *point = moved(*point));
            }
        }
    }

    /// 濃淡の画像、左端、基準線から見た上端。
    fn rasterize(mut self, is_smooth: bool) -> (Mask, i32, i32) {
        let (mut low, mut high) = (point(f32::MAX, f32::MAX), point(f32::MIN, f32::MIN));
        for point in self.points_mut() {
            low = Point {
                x: low.x.min(point.x),
                y: low.y.min(point.y),
            };
            high = Point {
                x: high.x.max(point.x),
                y: high.y.max(point.y),
            };
        }
        if low.x >= high.x || low.y >= high.y {
            return (Mask::new(0, 0, 0), 0, 0);
        }
        let (left, top) = (low.x.floor(), high.y.ceil());
        let (width, height) = ((high.x.ceil() - left) as usize, (top - low.y.floor()) as usize);
        self.points_mut()
            .for_each(|at| *at = point(at.x - left, top - at.y));
        let mut rasterizer = Rasterizer::new(width, height);
        for contour in &self.contours {
            let mut at = contour.start;
            for &segment in &contour.segments {
                at = match segment {
                    Segment::Line(end) => {
                        rasterizer.draw_line(at, end);
                        end
                    }
                    Segment::Quad(a, end) => {
                        rasterizer.draw_quad(at, a, end);
                        end
                    }
                    Segment::Cubic(a, b, end) => {
                        rasterizer.draw_cubic(at, a, b, end);
                        end
                    }
                };
            }
            rasterizer.draw_line(at, contour.start);
        }
        let mut pixels = vec![0; width * height];
        rasterizer.for_each_pixel(|index, coverage| {
            pixels[index] = match is_smooth {
                true => (coverage.min(1.0) * 255.0).round() as u8,
                false => u8::from(coverage >= 0.5) * 255,
            };
        });
        (
            Mask::from_pixels(width as i32, height as i32, pixels),
            left as i32,
            top as i32,
        )
    }
}

impl PathSink for Path {
    fn move_to(&mut self, x: f32, y: f32) {
        let start = self.scaled(x, y);
        self.contours.push(Contour {
            start,
            segments: Vec::new(),
        });
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.push(Segment::Line(self.scaled(x, y)));
    }

    fn quad_to(&mut self, ax: f32, ay: f32, x: f32, y: f32) {
        self.push(Segment::Quad(self.scaled(ax, ay), self.scaled(x, y)));
    }

    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.push(Segment::Cubic(
            self.scaled(ax, ay),
            self.scaled(bx, by),
            self.scaled(x, y),
        ));
    }

    fn close(&mut self) {}
}

impl Face {
    /// 左上の `(x, y)` から文字の輪郭を足し、次の文字の位置を返す。
    pub fn append_outline(
        &self,
        code: u16,
        spec: &FontSpec,
        (x, baseline): (f32, f32),
        builder: &mut tiny_skia::PathBuilder,
    ) -> Option<f32> {
        let id = self.find(code)?;
        let mut path = self.path(id, spec)?;
        path.points_mut()
            .for_each(|point| *point = self::point(x + point.x, baseline - point.y));
        for contour in &path.contours {
            builder.move_to(contour.start.x, contour.start.y);
            for segment in &contour.segments {
                match *segment {
                    Segment::Line(end) => builder.line_to(end.x, end.y),
                    Segment::Quad(a, end) => builder.quad_to(a.x, a.y, end.x, end.y),
                    Segment::Cubic(a, b, end) => builder.cubic_to(a.x, a.y, b.x, b.y, end.x, end.y),
                }
            }
            builder.close();
        }
        Some(x + self.font.glyph_metrics().h_advance(id) * spec.height.abs() as f32 / self.units)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 期待する値は、Windows の `GetOutlineTextMetrics` で測ったもの。
    #[cfg(windows)]
    #[test]
    fn ascends_like_gdi() {
        let Some(face) = Faces::default().find("Meiryo") else {
            return;
        };
        assert_eq!([10, 18, 26, 33].map(|size| face.ascent(size)), [9, 16, 23, 29]);
    }

    #[test]
    fn reads_windows_font_names() {
        let texts = ["Sample Bold", "ignored"].map(|text| {
            text.encode_utf16()
                .flat_map(u16::to_be_bytes)
                .collect::<Vec<u8>>()
        });
        // (プラットフォーム, 名前の種類, 長さ, 位置)
        let records = [
            (3, 1, texts[0].len(), 0),
            (3, 2, texts[1].len(), texts[0].len()),
            (1, 4, texts[1].len(), texts[0].len()),
        ];
        let mut names = [0, records.len() as u16, 6 + records.len() as u16 * 12]
            .map(u16::to_be_bytes)
            .concat();
        for (platform, kind, length, offset) in records {
            names.extend(
                [platform, 1, 0x411, kind, length as u16, offset as u16]
                    .map(u16::to_be_bytes)
                    .concat(),
            );
        }
        names.extend(texts.concat());
        let mut font = [0u8, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0].to_vec();
        font.extend(b"name");
        font.extend([0, 28, names.len() as u32].map(u32::to_be_bytes).concat());
        font.extend(names);
        assert_eq!(windows_names(&font, 0), ["Sample Bold"]);
    }
}
