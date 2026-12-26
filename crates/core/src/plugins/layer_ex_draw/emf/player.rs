//! EMF の記録を順に再生する。

use std::{collections::HashMap, rc::Rc};

use krkrz_graphics::{Bitmap, Mask, Rect as Area};
use tiny_skia::{FillRule, Path, PathBuilder, Point, Rect, Transform};

use super::{
    context::{Brush, Context, Font, Pen, Tool, opaque},
    dib::{self, Place},
    surface::{Clip, Ink, Overlay, Surface, ink_operation},
    text::Text,
};
use crate::plugins::layer_ex_draw::{
    canvas::floor,
    reader::Reader,
    shape::{add_arc, add_lines, rectangle},
};

/// 記録の番号。
mod kind {
    pub const POLY_BEZIER: u32 = 2;
    pub const POLYGON: u32 = 3;
    pub const POLYLINE: u32 = 4;
    pub const POLY_BEZIER_TO: u32 = 5;
    pub const POLY_POLYLINE: u32 = 7;
    pub const POLY_POLYGON: u32 = 8;
    pub const SET_WINDOW_EXTENT: u32 = 9;
    pub const SET_WINDOW_ORIGIN: u32 = 10;
    pub const SET_VIEWPORT_EXTENT: u32 = 11;
    pub const SET_VIEWPORT_ORIGIN: u32 = 12;
    pub const END: u32 = 14;
    pub const SET_PIXEL: u32 = 15;
    pub const SET_MAP_MODE: u32 = 17;
    pub const SET_BACK_MODE: u32 = 18;
    pub const SET_FILL_MODE: u32 = 19;
    pub const SET_OPERATION: u32 = 20;
    pub const SET_TEXT_ALIGN: u32 = 22;
    pub const SET_TEXT_COLOR: u32 = 24;
    pub const SET_BACK_COLOR: u32 = 25;
    pub const OFFSET_CLIP: u32 = 26;
    pub const MOVE_TO: u32 = 27;
    pub const KEEP_CLIP: u32 = 28;
    pub const EXCLUDE_CLIP: u32 = 29;
    pub const INTERSECT_CLIP: u32 = 30;
    pub const SCALE_VIEWPORT: u32 = 31;
    pub const SCALE_WINDOW: u32 = 32;
    pub const SAVE: u32 = 33;
    pub const RESTORE: u32 = 34;
    pub const SET_WORLD: u32 = 35;
    pub const MODIFY_WORLD: u32 = 36;
    pub const SELECT: u32 = 37;
    pub const CREATE_PEN: u32 = 38;
    pub const CREATE_BRUSH: u32 = 39;
    pub const DELETE: u32 = 40;
    pub const ANGLE_ARC: u32 = 41;
    pub const ELLIPSE: u32 = 42;
    pub const RECTANGLE: u32 = 43;
    pub const ROUND_RECTANGLE: u32 = 44;
    pub const ARC: u32 = 45;
    pub const CHORD: u32 = 46;
    pub const PIE: u32 = 47;
    pub const LINE_TO: u32 = 54;
    pub const ARC_TO: u32 = 55;
    pub const SET_ARC_DIRECTION: u32 = 57;
    pub const SET_MITER_LIMIT: u32 = 58;
    pub const BEGIN_PATH: u32 = 59;
    pub const END_PATH: u32 = 60;
    pub const CLOSE_FIGURE: u32 = 61;
    pub const FILL_PATH: u32 = 62;
    pub const STROKE_PATH: u32 = 64;
    pub const SELECT_CLIP_PATH: u32 = 67;
    pub const ABORT_PATH: u32 = 68;
    pub const FILL_REGION: u32 = 71;
    pub const INVERT_REGION: u32 = 73;
    pub const PAINT_REGION: u32 = 74;
    pub const SELECT_CLIP_REGION: u32 = 75;
    pub const BIT_BLT: u32 = 76;
    pub const STRETCH_BLT: u32 = 77;
    pub const PLG_BLT: u32 = 79;
    pub const SET_DIB: u32 = 80;
    pub const STRETCH_DIB: u32 = 81;
    pub const CREATE_FONT: u32 = 82;
    pub const TEXT_NARROW: u32 = 83;
    pub const TEXT: u32 = 84;
    /// ここから `POLY_POLYGON_SHORT` までは、座標が 16 ビットのもの。
    pub const POLY_BEZIER_SHORT: u32 = 85;
    pub const POLY_POLYGON_SHORT: u32 = 91;
    pub const CREATE_MONO_BRUSH: u32 = 93;
    pub const CREATE_EXTENDED_PEN: u32 = 95;
    pub const SMALL_TEXT: u32 = 108;
    pub const ALPHA_BLEND: u32 = 114;
    pub const TRANSPARENT_BLT: u32 = 116;
    pub const GRADIENT_FILL: u32 = 118;
}

/// 範囲を組み合わせる方法。
mod region {
    pub const AND: u32 = 1;
    pub const OR: u32 = 2;
    pub const XOR: u32 = 3;
    pub const DIFFERENCE: u32 = 4;
    pub const COPY: u32 = 5;
}

/// 転送先の色を反転する論理演算。
const INVERT: u8 = 0x55;

/// 塗ることと、線を引くことのどちらをするか。
#[derive(Clone, Copy)]
struct Parts {
    fill: bool,
    line: bool,
}

const BOTH: Parts = Parts {
    fill: true,
    line: true,
};
const FILL: Parts = Parts {
    fill: true,
    line: false,
};
const LINE: Parts = Parts {
    fill: false,
    line: true,
};

pub struct Player {
    pub context: Context,
    saved: Vec<Context>,
    tools: HashMap<u32, Tool>,
    surface: Surface,
    /// 記録したときの画面の座標から、描く画像の座標への変形。
    view: Transform,
    /// 記録したときの画面の、1 mm あたりの画素数。
    density: [f32; 2],
    /// `BeginPath` から集めている輪郭。
    collecting: Option<PathBuilder>,
    /// 続きの線をつなげられるかどうか。
    is_figure_open: bool,
    path: Option<Path>,
}

fn normalized([left, top, right, bottom]: [f32; 4]) -> [f32; 4] {
    [left.min(right), top.min(bottom), left.max(right), top.max(bottom)]
}

/// 楕円の中心から見た角度。度単位で、時計回り。
fn angle([left, top, right, bottom]: [f32; 4], [x, y]: [f32; 2]) -> f32 {
    let center = [(left + right) / 2.0, (top + bottom) / 2.0];
    let radius = [(right - left) / 2.0, (bottom - top) / 2.0];
    ((y - center[1]) / radius[1])
        .atan2((x - center[0]) / radius[0])
        .to_degrees()
}

impl Player {
    pub fn new(width: i32, height: i32, view: Transform, density: [f32; 2]) -> Self {
        Self {
            context: Context::default(),
            saved: Vec::new(),
            tools: HashMap::new(),
            surface: Surface::new(width, height),
            view,
            density,
            collecting: None,
            is_figure_open: false,
            path: None,
        }
    }

    pub fn finish(self) -> Bitmap {
        self.surface.finish()
    }

    /// 論理座標から、描く画像の座標への変形。
    pub fn place(&self) -> Transform {
        self.context
            .world
            .post_concat(self.context.page(self.density))
            .post_concat(self.view)
    }

    fn placed(&self, [x, y]: [f32; 2]) -> Point {
        let mut point = Point::from_xy(x, y);
        self.place().map_point(&mut point);
        point
    }

    pub fn play(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while let Some(head) = rest.get(..8) {
            let word = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
            let (kind, size) = (word(0), word(4) as usize);
            let Some((record, next)) = rest.split_at_checked(size).filter(|_| size >= 8) else {
                return;
            };
            // 読めない記録があっても、ほかの記録は使う。
            let _ = self.play_record(kind, record);
            if kind == kind::END {
                return;
            }
            rest = next;
        }
    }

    /// 知らない記録は飛ばす。中身が足りなければ `None`。
    fn play_record(&mut self, kind: u32, record: &[u8]) -> Option<()> {
        let mut reader = Reader(record.get(8..)?);
        match kind {
            kind::SET_WINDOW_EXTENT..=kind::SET_VIEWPORT_ORIGIN
            | kind::SET_MAP_MODE..=kind::SET_BACK_COLOR
            | kind::SCALE_VIEWPORT..=kind::MODIFY_WORLD
            | kind::SET_ARC_DIRECTION
            | kind::SET_MITER_LIMIT => self.change_context(kind, &mut reader),
            kind::SELECT..=kind::DELETE
            | kind::CREATE_FONT
            | kind::CREATE_MONO_BRUSH..=kind::CREATE_EXTENDED_PEN => {
                self.change_tools(kind, record, &mut reader)
            }
            kind::BEGIN_PATH..=kind::STROKE_PATH | kind::ABORT_PATH => self.change_path(kind),
            kind::OFFSET_CLIP
            | kind::KEEP_CLIP..=kind::INTERSECT_CLIP
            | kind::SELECT_CLIP_PATH
            | kind::SELECT_CLIP_REGION => self.change_clip(kind, &mut reader),
            kind::FILL_REGION | kind::INVERT_REGION | kind::PAINT_REGION => {
                self.draw_region(kind, &mut reader)
            }
            kind::BIT_BLT | kind::STRETCH_BLT | kind::ALPHA_BLEND | kind::TRANSPARENT_BLT => {
                self.draw_bitmap(kind, record, &mut reader)
            }
            kind::PLG_BLT => self.draw_slanted(record, &mut reader),
            kind::SET_DIB | kind::STRETCH_DIB => self.draw_dib(kind, record, &mut reader),
            kind::TEXT | kind::TEXT_NARROW => self.draw_text(Text::read(record, kind == kind::TEXT)?),
            kind::SMALL_TEXT => self.draw_text(Text::read_small(record)?),
            kind::GRADIENT_FILL => self.draw_gradient(&mut reader),
            kind::SET_PIXEL => {
                let at = self.placed(reader.integers()?);
                let color = opaque(reader.word()?);
                self.surface.set(&self.context.clip, at, color);
                Some(())
            }
            kind::POLY_BEZIER..=kind::POLY_POLYGON => self.draw_points(kind, false, &mut reader),
            kind::POLY_BEZIER_SHORT..=kind::POLY_POLYGON_SHORT => {
                let same = kind - kind::POLY_BEZIER_SHORT + kind::POLY_BEZIER;
                self.draw_points(same, true, &mut reader)
            }
            _ => self.draw_shape(kind, &mut reader),
        }
    }

    fn change_context(&mut self, kind: u32, reader: &mut Reader) -> Option<()> {
        const OPAQUE: u32 = 2;
        const WINDING: u32 = 2;
        const CLOCKWISE: u32 = 2;
        let context = &mut self.context;
        match kind {
            kind::SET_WINDOW_EXTENT => context.window.extent = reader.integers()?,
            kind::SET_WINDOW_ORIGIN => context.window.origin = reader.integers()?,
            kind::SET_VIEWPORT_EXTENT => context.viewport.extent = reader.integers()?,
            kind::SET_VIEWPORT_ORIGIN => context.viewport.origin = reader.integers()?,
            kind::SCALE_WINDOW | kind::SCALE_VIEWPORT => {
                let [across, across_base, down, down_base] = reader.integers()?;
                let frame = if kind == kind::SCALE_WINDOW {
                    &mut context.window
                } else {
                    &mut context.viewport
                };
                frame.extent[0] *= across / across_base;
                frame.extent[1] *= down / down_base;
            }
            kind::SET_MAP_MODE => context.map_mode = reader.word()?,
            kind::SET_BACK_MODE => context.fills_back = reader.word()? == OPAQUE,
            kind::SET_FILL_MODE => context.is_winding = reader.word()? == WINDING,
            kind::SET_OPERATION => context.operation = ink_operation(reader.word()?),
            kind::SET_TEXT_ALIGN => context.text_align = reader.word()?,
            kind::SET_TEXT_COLOR => context.text_color = opaque(reader.word()?),
            kind::SET_BACK_COLOR => context.back_color = opaque(reader.word()?),
            kind::SET_ARC_DIRECTION => context.is_clockwise = reader.word()? == CLOCKWISE,
            kind::SET_MITER_LIMIT => context.miter_limit = reader.number()?,
            kind::SAVE => self.saved.push(self.context.clone()),
            kind::RESTORE => {
                let level = reader.int()?;
                let level = if level < 0 {
                    self.saved.len().checked_sub(level.unsigned_abs() as usize)?
                } else {
                    (level as usize).checked_sub(1)?
                };
                self.context = self.saved.get(level)?.clone();
                self.saved.truncate(level);
            }
            kind::SET_WORLD => context.world = read_transform(reader)?,
            kind::MODIFY_WORLD => {
                let change = read_transform(reader)?;
                context.world = match reader.word()? {
                    1 => Transform::identity(),
                    2 => context.world.pre_concat(change),
                    3 => context.world.post_concat(change),
                    _ => change,
                };
            }
            _ => {}
        }
        Some(())
    }

    fn change_tools(&mut self, kind: u32, record: &[u8], reader: &mut Reader) -> Option<()> {
        const IS_STOCK: u32 = 0x8000_0000;
        let id = reader.word()?;
        let tool = match kind {
            kind::SELECT => {
                if id & IS_STOCK != 0 {
                    self.context.select(&Tool::stock(id & !IS_STOCK)?);
                } else {
                    self.context.select(self.tools.get(&id)?);
                }
                return Some(());
            }
            kind::DELETE => {
                self.tools.remove(&id);
                return Some(());
            }
            kind::CREATE_PEN => Tool::Pen(Pen::read(reader)?),
            kind::CREATE_EXTENDED_PEN => Tool::Pen(Pen::read_extended(reader, self.context.miter_limit)?),
            kind::CREATE_BRUSH => Tool::Brush(Brush::read(reader)?),
            kind::CREATE_FONT => Tool::Font(Font::read(reader)?),
            _ => {
                reader.word()?;
                let place = Place {
                    info: (reader.word()?, reader.word()?),
                    pixels: (reader.word()?, reader.word()?),
                };
                Tool::Brush(Brush::Pattern(Rc::new(place.read(record, false)?)))
            }
        };
        self.tools.insert(id, tool);
        Some(())
    }

    fn change_path(&mut self, kind: u32) -> Option<()> {
        match kind {
            kind::BEGIN_PATH => {
                self.collecting = Some(PathBuilder::new());
                self.is_figure_open = false;
                self.path = None;
            }
            kind::END_PATH => self.path = self.collecting.take()?.finish(),
            kind::ABORT_PATH => (self.collecting, self.path) = (None, None),
            kind::CLOSE_FIGURE => {
                self.collecting.as_mut()?.close();
                self.is_figure_open = false;
            }
            _ => {
                let parts = match kind {
                    kind::FILL_PATH => FILL,
                    kind::STROKE_PATH => LINE,
                    _ => BOTH,
                };
                let path = self.path.take()?;
                self.paint(&path, parts);
            }
        }
        Some(())
    }

    /// `path` は描く画像の座標。
    fn paint(&mut self, path: &Path, parts: Parts) {
        let context = &self.context;
        if let Some(ink) = context.ink().filter(|_| parts.fill) {
            let rule = self.fill_rule();
            self.surface
                .fill(&context.clip, path, rule, &ink, context.operation);
        }
        let Some(color) = context.pen.color.filter(|_| parts.line) else {
            return;
        };
        let place = self.place();
        let scale = (place.sx * place.sy - place.kx * place.ky).abs().sqrt();
        let pen = &context.pen;
        if pen.is_thin || pen.stroke.width * scale <= 1.0 {
            self.surface
                .draw_thin(&context.clip, path, color, &pen.dashes, context.operation);
            return;
        }
        // 太さは論理座標で決まり、描くときに整数の画素数に丸められる。
        let mut stroke = pen.stroke.clone();
        stroke.width = (stroke.width * scale).round() / scale;
        let outline = place
            .invert()
            .and_then(|inverse| path.clone().transform(inverse))
            .and_then(|path| match &pen.stroke.dash {
                Some(dash) => path.dash(dash, scale),
                None => Some(path),
            })
            .and_then(|path| path.stroke(&stroke, scale))
            .and_then(|path| path.transform(place));
        if let Some(outline) = outline {
            self.surface.fill(
                &context.clip,
                &outline,
                FillRule::Winding,
                &Ink::Solid(color),
                context.operation,
            );
        }
    }

    fn fill_rule(&self) -> FillRule {
        if self.context.is_winding {
            FillRule::Winding
        } else {
            FillRule::EvenOdd
        }
    }

    /// 論理座標の輪郭を描くか、集めている輪郭に加える。
    fn draw(&mut self, shape: PathBuilder, parts: Parts) -> Option<()> {
        let path = shape.finish()?.transform(self.place())?;
        match &mut self.collecting {
            Some(collecting) => {
                collecting.push_path(&path);
                self.is_figure_open = false;
            }
            None => self.paint(&path, parts),
        }
        Some(())
    }

    /// 今の位置から続く線を描き、終わりに移る。`add` には、始めの点を入れた輪郭を渡す。
    fn draw_on(&mut self, end: [f32; 2], add: impl FnOnce(&mut PathBuilder, &dyn Fn([f32; 2]) -> Point)) {
        let place = self.place();
        let placed = |[x, y]: [f32; 2]| {
            let mut point = Point::from_xy(x, y);
            place.map_point(&mut point);
            point
        };
        let start = placed(self.context.position);
        let mut own = PathBuilder::new();
        let is_collecting = self.collecting.is_some();
        let builder = self.collecting.as_mut().unwrap_or(&mut own);
        if !is_collecting || !self.is_figure_open {
            builder.move_to(start.x, start.y);
        }
        add(builder, &placed);
        self.is_figure_open = is_collecting;
        self.context.position = end;
        if let Some(path) = own.finish() {
            self.paint(&path, LINE);
        }
    }

    fn draw_points(&mut self, kind: u32, is_short: bool, reader: &mut Reader) -> Option<()> {
        reader.bytes(16)?;
        let read = |reader: &mut Reader, count: u32| -> Option<Vec<[f32; 2]>> {
            (0..count)
                .map(|_| {
                    if is_short {
                        Some([reader.short()?.into(), reader.short()?.into()])
                    } else {
                        reader.integers()
                    }
                })
                .collect()
        };
        let mut shape = PathBuilder::new();
        if matches!(kind, kind::POLY_POLYLINE | kind::POLY_POLYGON) {
            let figures = reader.word()?;
            reader.word()?;
            let counts: Vec<u32> = (0..figures).map(|_| reader.word()).collect::<Option<_>>()?;
            let is_closed = kind == kind::POLY_POLYGON;
            for count in counts {
                add_lines(&mut shape, &read(reader, count)?, is_closed);
            }
            return self.draw(shape, if is_closed { BOTH } else { LINE });
        }
        let count = reader.word()?;
        let points = read(reader, count)?;
        match kind {
            kind::POLYGON => {
                add_lines(&mut shape, &points, true);
                self.draw(shape, BOTH)
            }
            kind::POLYLINE => {
                add_lines(&mut shape, &points, false);
                self.draw(shape, LINE)
            }
            kind::POLY_BEZIER => {
                let (start, rest) = points.split_first()?;
                shape.move_to(start[0], start[1]);
                for [a, b, c] in rest.as_chunks().0 {
                    shape.cubic_to(a[0], a[1], b[0], b[1], c[0], c[1]);
                }
                self.draw(shape, LINE)
            }
            _ => {
                let is_curve = kind == kind::POLY_BEZIER_TO;
                self.draw_on(*points.last()?, |builder, placed| {
                    if is_curve {
                        for controls in points.as_chunks::<3>().0 {
                            let [a, b, c] = controls.map(placed);
                            builder.cubic_to(a.x, a.y, b.x, b.y, c.x, c.y);
                        }
                    } else {
                        for point in points.iter().map(|point| placed(*point)) {
                            builder.line_to(point.x, point.y);
                        }
                    }
                });
                Some(())
            }
        }
    }

    /// 枠の記録は、右端と下端の画素を含む。
    fn draw_shape(&mut self, kind: u32, reader: &mut Reader) -> Option<()> {
        let mut shape = PathBuilder::new();
        match kind {
            kind::MOVE_TO => {
                self.context.position = reader.integers()?;
                self.is_figure_open = false;
                return Some(());
            }
            kind::LINE_TO => {
                let end = reader.integers()?;
                self.draw_on(end, |builder, placed| {
                    let end = placed(end);
                    builder.line_to(end.x, end.y);
                });
                return Some(());
            }
            kind::ANGLE_ARC => {
                let [x, y] = reader.integers()?;
                let radius = reader.word()? as f32;
                let [start, sweep] = reader.numbers()?;
                let area = [x - radius, y - radius, radius * 2.0, radius * 2.0];
                return self.draw_arc_on(area, -start, -sweep);
            }
            kind::RECTANGLE => {
                let [left, top, right, bottom] = normalized(reader.integers()?);
                add_lines(
                    &mut shape,
                    &rectangle([left, top, right - left, bottom - top]),
                    true,
                );
            }
            kind::ELLIPSE => {
                let [left, top, right, bottom] = normalized(reader.integers()?);
                shape.push_oval(Rect::from_ltrb(left, top, right, bottom)?);
            }
            kind::ROUND_RECTANGLE => {
                let frame = normalized(reader.integers()?);
                add_round_rectangle(&mut shape, frame, reader.integers()?);
            }
            kind::ARC | kind::CHORD | kind::PIE | kind::ARC_TO => {
                let frame = normalized(reader.integers()?);
                let [start, end] = [angle(frame, reader.integers()?), angle(frame, reader.integers()?)];
                let turn = if self.context.is_clockwise { 1.0 } else { -1.0 };
                // 始まりと終わりが同じなら 1 周する。
                let sweep = match ((end - start) * turn).rem_euclid(360.0) {
                    0.0 => 360.0,
                    sweep => sweep,
                } * turn;
                let [left, top, right, bottom] = frame;
                let area = [left, top, right - left, bottom - top];
                if kind == kind::ARC_TO {
                    return self.draw_arc_on(area, start, sweep);
                }
                add_arc(&mut shape, area, start, sweep, kind == kind::PIE);
                if kind == kind::ARC {
                    return self.draw(shape, LINE);
                }
                if kind == kind::CHORD {
                    shape.close();
                }
            }
            _ => return Some(()),
        }
        self.draw(shape, BOTH)
    }

    /// 今の位置から弧の始まりまでの線と、弧を描く。
    fn draw_arc_on(&mut self, area: [f32; 4], start: f32, sweep: f32) -> Option<()> {
        let mut arc = PathBuilder::new();
        add_arc(&mut arc, area, start, sweep, false);
        let arc = arc.finish()?;
        let end = arc.points().last().map(|point| [point.x, point.y])?;
        self.draw_on(end, |builder, placed| {
            for segment in arc.segments() {
                match segment {
                    tiny_skia::PathSegment::MoveTo(point) => {
                        let point = placed([point.x, point.y]);
                        builder.line_to(point.x, point.y);
                    }
                    tiny_skia::PathSegment::CubicTo(a, b, c) => {
                        let [a, b, c] = [a, b, c].map(|point| placed([point.x, point.y]));
                        builder.cubic_to(a.x, a.y, b.x, b.y, c.x, c.y);
                    }
                    _ => {}
                }
            }
        });
        Some(())
    }

    /// 記録したときの画面の座標で書かれた範囲。
    fn region(&self, reader: &mut Reader) -> Option<Path> {
        let header = reader.word()? as usize;
        reader.word()?;
        let count = reader.word()?;
        reader.bytes(header.checked_sub(12)?)?;
        let mut shape = PathBuilder::new();
        for _ in 0..count {
            let [left, top, right, bottom] = reader.integers()?;
            if let Some(area) = Rect::from_ltrb(left, top, right, bottom) {
                shape.push_rect(area);
            }
        }
        shape.finish()?.transform(self.view)
    }

    fn draw_region(&mut self, kind: u32, reader: &mut Reader) -> Option<()> {
        reader.bytes(16)?;
        let length = reader.word()? as usize;
        let ink = match kind {
            kind::FILL_REGION => {
                let id = reader.word()?;
                let mut context = self.context.clone();
                context.select(self.tools.get(&id)?);
                context.ink()
            }
            kind::PAINT_REGION => self.context.ink(),
            _ => Some(Ink::Solid(0)),
        }?;
        let path = self.region(&mut Reader(reader.bytes(length)?))?;
        let operation = if kind == kind::INVERT_REGION {
            INVERT
        } else {
            self.context.operation
        };
        self.surface
            .fill(&self.context.clip, &path, FillRule::Winding, &ink, operation);
        Some(())
    }

    fn change_clip(&mut self, kind: u32, reader: &mut Reader) -> Option<()> {
        let (path, rule, mode) = match kind {
            kind::KEEP_CLIP => {
                self.context.outer_clip = self.context.clip.clone();
                return Some(());
            }
            kind::OFFSET_CLIP => {
                let [x, y] = reader.integers()?;
                let place = self.place();
                let across = (place.sx * x + place.kx * y).round() as i32;
                let down = (place.ky * x + place.sy * y).round() as i32;
                let clip = self.context.clip.clone()?;
                let bounds = self.surface.bounds();
                let mut moved = Mask::new(bounds.width(), bounds.height(), 0);
                moved.copy(across, down, &clip, bounds);
                self.context.clip = Some(Rc::new(moved));
                return Some(());
            }
            kind::SELECT_CLIP_PATH => (self.path.take(), self.fill_rule(), reader.word()?),
            kind::SELECT_CLIP_REGION => {
                let length = reader.word()? as usize;
                let mode = reader.word()?;
                if length == 0 {
                    self.context.clip = self.context.outer_clip.clone();
                    return Some(());
                }
                let region = self.region(&mut Reader(reader.bytes(length)?));
                (region, FillRule::Winding, mode)
            }
            _ => {
                let [left, top, right, bottom] = normalized(reader.integers()?);
                let path = Rect::from_ltrb(left, top, right, bottom)
                    .map(PathBuilder::from_rect)
                    .and_then(|path| path.transform(self.place()));
                let mode = if kind == kind::EXCLUDE_CLIP {
                    region::DIFFERENCE
                } else {
                    region::AND
                };
                (path, FillRule::Winding, mode)
            }
        };
        self.context.clip = self.combined_clip(path, rule, mode);
        Some(())
    }

    fn combined_clip(&self, path: Option<Path>, rule: FillRule, mode: u32) -> Clip {
        let bounds = self.surface.bounds();
        let mut added = Mask::new(bounds.width(), bounds.height(), 0);
        if let Some((area, mask)) = path.and_then(|path| self.surface.mask(&path, rule, false)) {
            added.copy(area.left, area.top, &mask, mask.bounds());
        }
        let last = match mode {
            region::COPY => &self.context.outer_clip,
            _ => &self.context.clip,
        };
        let is_open = |clip: &Clip, index: usize| clip.as_ref().is_none_or(|clip| clip.pixels()[index] != 0);
        for (index, level) in added.pixels_mut().iter_mut().enumerate() {
            let (last, new) = (is_open(last, index), *level != 0);
            let is_open = match mode {
                region::OR => last || new,
                region::XOR => last != new,
                region::DIFFERENCE => last && !new,
                _ => last && new,
            };
            *level = if is_open { 255 } else { 0 };
        }
        Some(Rc::new(added))
    }

    /// 1×1 の正方形を、転送先の範囲へ移す変形。傾いていなければ、画素の境に合わせる。
    fn target(&self, [x, y, width, height]: [f32; 4]) -> Transform {
        let place = self.place();
        let target = place.pre_translate(x, y).pre_scale(width, height);
        if target.kx != 0.0 || target.ky != 0.0 {
            return target;
        }
        let (left, top) = (target.tx.round(), target.ty.round());
        let right = (target.tx + target.sx).round();
        let bottom = (target.ty + target.sy).round();
        Transform::from_row(right - left, 0.0, 0.0, bottom - top, left, top)
    }

    fn draw_bitmap(&mut self, kind: u32, record: &[u8], reader: &mut Reader) -> Option<()> {
        const USES_ALPHA: u32 = 1;
        reader.bytes(16)?;
        let to: [f32; 4] = reader.integers()?;
        let option = reader.word()?;
        let [x, y] = reader.integers()?;
        reader.bytes(24 + 4 + 4)?;
        let place = Place {
            info: (reader.word()?, reader.word()?),
            pixels: (reader.word()?, reader.word()?),
        };
        let [width, height] = if kind == kind::BIT_BLT {
            [to[2], to[3]]
        } else {
            reader.integers()?
        };
        let overlay = match kind {
            kind::ALPHA_BLEND => Overlay::Alpha(option >> 16 & 0xff, option >> 24 & USES_ALPHA != 0),
            kind::TRANSPARENT_BLT => Overlay::Key(opaque(option) & 0x00ff_ffff),
            _ => Overlay::Raster((option >> 16) as u8),
        };
        let source = if place.is_empty() {
            None
        } else {
            Some(place.read(record, kind == kind::ALPHA_BLEND)?)
        };
        self.draw_source(source.as_ref(), [x, y, width, height], self.target(to), overlay)
    }

    /// 平行四辺形に変形する転送。
    fn draw_slanted(&mut self, record: &[u8], reader: &mut Reader) -> Option<()> {
        reader.bytes(16)?;
        let [x0, y0, x1, y1, x2, y2] = reader.integers()?;
        let from = reader.integers()?;
        reader.bytes(24 + 4 + 4)?;
        let place = Place {
            info: (reader.word()?, reader.word()?),
            pixels: (reader.word()?, reader.word()?),
        };
        let source = place.read(record, false)?;
        let target = Transform::from_row(x1 - x0, y1 - y0, x2 - x0, y2 - y0, x0, y0);
        self.draw_source(
            Some(&source),
            from,
            target.post_concat(self.place()),
            Overlay::Raster(super::surface::COPY_SOURCE),
        )
    }

    fn draw_dib(&mut self, kind: u32, record: &[u8], reader: &mut Reader) -> Option<()> {
        reader.bytes(16)?;
        let [to_x, to_y] = reader.integers()?;
        let [x, mut y, width, height]: [f32; 4] = reader.integers()?;
        let place = Place {
            info: (reader.word()?, reader.word()?),
            pixels: (reader.word()?, reader.word()?),
        };
        reader.word()?;
        let (operation, size) = if kind == kind::STRETCH_DIB {
            ((reader.word()? >> 16) as u8, reader.integers()?)
        } else {
            (super::surface::COPY_SOURCE, [width, height])
        };
        let source = place.read(record, false)?;
        let info = record.get(place.info.0 as usize..)?;
        if dib::is_bottom_up(info) {
            y = source.height() as f32 - y - height;
        }
        self.draw_source(
            Some(&source),
            [x, y, width, height],
            self.target([to_x, to_y, size[0], size[1]]),
            Overlay::Raster(operation),
        )
    }

    fn draw_source(
        &mut self,
        source: Option<&Bitmap>,
        from: [f32; 4],
        target: Transform,
        overlay: Overlay,
    ) -> Option<()> {
        let context = &self.context;
        // 塗りがないときは、塗りを使う演算だけを飛ばす。
        let ink = context.ink();
        let (ink, overlay) = match (&ink, overlay) {
            (Some(ink), overlay) => (ink, overlay),
            (None, Overlay::Raster(code)) if code >> 4 != code & 15 => return Some(()),
            (None, overlay) => (&Ink::Solid(0), overlay),
        };
        self.surface
            .draw_image(&context.clip, (source, from), target, (ink, overlay))
    }

    fn draw_gradient(&mut self, reader: &mut Reader) -> Option<()> {
        const DOWN: u32 = 1;
        const TRIANGLES: u32 = 2;
        reader.bytes(16)?;
        let (count, meshes, mode) = (reader.word()?, reader.word()?, reader.word()?);
        let vertices: Vec<(Point, [f32; 3])> = (0..count)
            .map(|_| {
                let at = self.placed(reader.integers()?);
                let mut channel = || Some(f32::from(reader.short()? as u16) / 256.0);
                let color = [channel()?, channel()?, channel()?];
                channel()?;
                Some((at, color))
            })
            .collect::<Option<_>>()?;
        let packed = |color: [f32; 3]| {
            let [red, green, blue] = color.map(|value| value.clamp(0.0, 255.0) as u8);
            u32::from_le_bytes([blue, green, red, 0xff])
        };
        for _ in 0..meshes {
            let mut vertex = || vertices.get(reader.word()? as usize).copied();
            let (first, second) = (vertex()?, vertex()?);
            if mode != TRIANGLES {
                let area = normalized([first.0.x, first.0.y, second.0.x, second.0.y]);
                let area = area.map(|value| value.round() as i32);
                let [left, top, right, bottom] = area;
                let area = Area {
                    left,
                    top,
                    right,
                    bottom,
                };
                self.surface.shade(&self.context.clip, area, |x, y| {
                    let rate = if mode == DOWN {
                        (y as f32 - first.0.y) / (second.0.y - first.0.y)
                    } else {
                        (x as f32 - first.0.x) / (second.0.x - first.0.x)
                    };
                    Some(packed(std::array::from_fn(|index| {
                        first.1[index] + (second.1[index] - first.1[index]) * rate
                    })))
                });
                continue;
            }
            let third = vertex()?;
            let origin = first.0;
            // 2 つの辺を軸とする座標に直す。
            let sides = Transform::from_row(
                second.0.x - origin.x,
                second.0.y - origin.y,
                third.0.x - origin.x,
                third.0.y - origin.y,
                origin.x,
                origin.y,
            );
            let Some(inverse) = sides.invert() else { continue };
            let points = [first.0, second.0, third.0];
            let limit = |pick: fn(&Point) -> f32, choose: fn(f32, f32) -> f32| {
                points.iter().map(pick).reduce(choose).unwrap_or_default()
            };
            let area = floor([
                limit(|point| point.x, f32::min),
                limit(|point| point.y, f32::min),
                limit(|point| point.x, f32::max),
                limit(|point| point.y, f32::max),
            ]);
            self.surface.shade(&self.context.clip, area, |x, y| {
                let mut at = Point::from_xy(x as f32, y as f32);
                inverse.map_point(&mut at);
                (at.x >= 0.0 && at.y >= 0.0 && at.x + at.y < 1.0).then(|| {
                    packed(std::array::from_fn(|index| {
                        first.1[index]
                            + (second.1[index] - first.1[index]) * at.x
                            + (third.1[index] - first.1[index]) * at.y
                    }))
                })
            });
        }
        Some(())
    }

    /// 文字の後ろを塗る。`own` は `area` から論理座標への変形。
    pub fn fill_back(&mut self, area: Option<Rect>, own: Transform) {
        let path = area.map(PathBuilder::from_rect);
        let place = own.post_concat(self.place());
        if let Some(path) = path.and_then(|path| path.transform(place)) {
            let ink = Ink::Solid(self.context.back_color);
            self.surface.fill(
                &self.context.clip,
                &path,
                FillRule::Winding,
                &ink,
                super::surface::COPY_INK,
            );
        }
    }

    /// 論理座標の輪郭を、文字の色で塗る。
    pub fn fill_text(&mut self, path: Path) {
        let Some(path) = path.transform(self.place()) else {
            return;
        };
        match &mut self.collecting {
            Some(collecting) => collecting.push_path(&path),
            None => self
                .surface
                .fill_smooth(&self.context.clip, &path, self.context.text_color),
        }
    }
}

fn read_transform(reader: &mut Reader) -> Option<Transform> {
    let [a, b, c, d, e, f] = reader.numbers()?;
    Some(Transform::from_row(a, b, c, d, e, f))
}

fn add_round_rectangle(builder: &mut PathBuilder, [left, top, right, bottom]: [f32; 4], corner: [f32; 2]) {
    /// 4 分の 1 の円を 3 次曲線で表すときの、制御点までの距離。
    const HANDLE: f32 = 0.552_284_8;
    let across = (corner[0].abs() / 2.0).min((right - left) / 2.0);
    let down = (corner[1].abs() / 2.0).min((bottom - top) / 2.0);
    let (inner_across, inner_down) = (across * (1.0 - HANDLE), down * (1.0 - HANDLE));
    builder.move_to(left + across, top);
    builder.line_to(right - across, top);
    builder.cubic_to(
        right - inner_across,
        top,
        right,
        top + inner_down,
        right,
        top + down,
    );
    builder.line_to(right, bottom - down);
    builder.cubic_to(
        right,
        bottom - inner_down,
        right - inner_across,
        bottom,
        right - across,
        bottom,
    );
    builder.line_to(left + across, bottom);
    builder.cubic_to(
        left + inner_across,
        bottom,
        left,
        bottom - inner_down,
        left,
        bottom - down,
    );
    builder.line_to(left, top + down);
    builder.cubic_to(
        left,
        top + inner_down,
        left + inner_across,
        top,
        left + across,
        top,
    );
    builder.close();
}
