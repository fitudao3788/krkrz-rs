//! 文字の描画。

use tiny_skia::{PathBuilder, Rect, Transform};

use super::{context::OUTLINE_SIZE, player::Player};
use crate::{engine::engine, plugins::layer_ex_draw::reader::Reader, text::decode_shift_jis};

/// 文字のそろえ方 (`SetTextAlign`)。
const UPDATES_POSITION: u32 = 1;
const HORIZONTAL: u32 = 6;
const RIGHT: u32 = 2;
const CENTER: u32 = 6;
const VERTICAL: u32 = 24;
const BOTTOM: u32 = 8;
const BASELINE: u32 = 24;

/// `ExtTextOut` の指定。
const FILLS_AREA: u32 = 2;
const GLYPH_NUMBERS: u32 = 0x10;
const HAS_VERTICAL_STEPS: u32 = 0x2000;

/// 描く文字と、その置き方。
pub struct Text {
    pub at: [f32; 2],
    pub units: Vec<u16>,
    pub options: u32,
    /// 塗りつぶす範囲。
    pub area: [f32; 4],
    /// 次の文字までの距離。なければフォントから決める。
    pub steps: Vec<f32>,
}

impl Text {
    /// `record` は記録の全体。`is_wide` でなければ 1 バイトの文字で書かれている。
    pub fn read(record: &[u8], is_wide: bool) -> Option<Self> {
        const START: usize = 36;
        let mut reader = Reader(record.get(START..)?);
        let at = reader.integers()?;
        let count = reader.word()? as usize;
        let text_at = reader.word()? as usize;
        let options = reader.word()?;
        let area = reader.integers()?;
        let steps_at = reader.word()? as usize;
        let size = if is_wide { 2 } else { 1 };
        let bytes = record.get(text_at..text_at.checked_add(count.checked_mul(size)?)?)?;
        let units = if is_wide {
            bytes
                .as_chunks()
                .0
                .iter()
                .map(|unit| u16::from_le_bytes(*unit))
                .collect()
        } else {
            decode_shift_jis(bytes)
        };
        let stride = if options & HAS_VERTICAL_STEPS != 0 { 8 } else { 4 };
        let steps = record
            .get(steps_at..)
            .filter(|_| steps_at != 0 && is_wide)
            .unwrap_or_default()
            .chunks_exact(stride)
            .take(count)
            .map(|step| i32::from_le_bytes([step[0], step[1], step[2], step[3]]) as f32)
            .collect();
        Some(Self {
            at,
            units,
            options,
            area,
            steps,
        })
    }

    /// `SmallTextOut` の記録。
    pub fn read_small(record: &[u8]) -> Option<Self> {
        const HAS_NO_AREA: u32 = 0x100;
        const IS_NARROW: u32 = 0x200;
        let mut reader = Reader(record.get(8..)?);
        let at = reader.integers()?;
        let count = reader.word()?;
        let options = reader.word()?;
        reader.bytes(12)?;
        let area = if options & HAS_NO_AREA == 0 {
            reader.integers()?
        } else {
            [0.0; 4]
        };
        let unit = |_| {
            if options & IS_NARROW != 0 {
                Some(reader.bytes(1)?[0].into())
            } else {
                reader.short().map(|unit| unit as u16)
            }
        };
        Some(Self {
            at,
            units: (0..count).map(unit).collect::<Option<_>>()?,
            options,
            area,
            steps: Vec::new(),
        })
    }
}

impl Player {
    pub fn draw_text(&mut self, text: Text) -> Option<()> {
        if text.options & FILLS_AREA != 0 {
            let [left, top, right, bottom] = text.area;
            self.fill_back(Rect::from_ltrb(left, top, right, bottom), Transform::identity());
        }
        // 字形の番号は、記録したときと同じフォントでしか使えない。
        if text.options & GLYPH_NUMBERS != 0 || text.units.is_empty() {
            return Some(());
        }
        let context = &self.context;
        let (align, style) = (context.text_align, context.font.clone());
        let (font, is_overstruck) = engine().fonts.open_gdi(&style.spec);
        let layout = font.line_layout();
        let scale = if style.height < 0.0 {
            -style.height / OUTLINE_SIZE as f32
        } else {
            style.height / layout.bottom as f32
        };
        // 下線などと字形の位置は、描く先の画素の単位に丸める。
        let pixels = (scale * self.place().sy.abs()).max(f32::EPSILON);
        // 太字専用の書体がなければ、横に 1 画素ずらした字形を重ねる。
        let overstrike = if is_overstruck { 1.0 / pixels } else { 0.0 };
        let mut glyphs = PathBuilder::new();
        let mut width = 0.0;
        for (index, unit) in text.units.iter().enumerate() {
            let (glyph, advance) = font.outline(&[*unit], (width, 0.0));
            if let Some(glyph) = glyph.finish() {
                glyphs.push_path(&glyph);
                let shifted =
                    is_overstruck.then(|| glyph.transform(Transform::from_translate(overstrike, 0.0)));
                if let Some(shifted) = shifted.flatten() {
                    glyphs.push_path(&shifted);
                }
            }
            width += text
                .steps
                .get(index)
                .map_or(advance + overstrike, |step| step / scale);
        }
        let left = match align & HORIZONTAL {
            CENTER => -width / 2.0,
            RIGHT => -width,
            _ => 0.0,
        };
        let top = match align & VERTICAL {
            BASELINE => -layout.ascent as f32,
            BOTTOM => -layout.bottom as f32,
            _ => 0.0,
        };
        // GDI と同じく、基準線と、下線などの位置と太さは、描く先の画素の単位に丸める。
        let snap = |value: i32| (value as f32 * pixels).round();
        let top = (top * pixels).round() / pixels;
        let is_tracking = align & UPDATES_POSITION != 0;
        let [x, y] = if is_tracking { context.position } else { text.at };
        // GDI は、文字の基準の点を、描く先の画素にそろえる。
        let [x, y] = snapped(self.place(), [x, y]);
        // 上下が逆の座標でも、文字は逆さにしない。
        let upright = if self.place().sy < 0.0 { -scale } else { scale };
        let own = Transform::from_translate(left, top)
            .post_scale(scale, upright)
            .post_rotate(-style.angle)
            .post_translate(x, y);
        let line = |at: i32| {
            let top = snap(layout.ascent) + snap(at - layout.ascent);
            let thickness = snap(layout.thickness).max(1.0);
            // 塗りは画素の中心を整数の座標に置くので、半画素ずらして境目に合わせる。
            let edge = |at: f32| (at - 0.5) / pixels;
            Rect::from_xywh(edge(0.0), edge(top), width, thickness / pixels)
        };
        let lines = [
            (style.spec.underline, layout.underline),
            (style.spec.strikeout, layout.strikeout),
        ];
        if self.context.fills_back {
            self.fill_back(Rect::from_xywh(0.0, 0.0, width, layout.bottom as f32), own);
        }
        let lines = lines
            .into_iter()
            .filter_map(|(is_drawn, at)| line(at).filter(|_| is_drawn).map(PathBuilder::from_rect));
        for path in glyphs.finish().into_iter().chain(lines) {
            if let Some(path) = path.transform(own) {
                self.fill_text(path);
            }
        }
        if is_tracking {
            self.context.position[0] += width * scale;
        }
        Some(())
    }
}

/// 描く先で、画素の境目になる位置にする。
fn snapped(place: Transform, [x, y]: [f32; 2]) -> [f32; 2] {
    let mut point = tiny_skia::Point::from_xy(x, y);
    place.map_point(&mut point);
    point = tiny_skia::Point::from_xy(point.x.round(), point.y.round());
    match place.invert() {
        Some(inverse) => {
            inverse.map_point(&mut point);
            [point.x, point.y]
        }
        None => [x, y],
    }
}
