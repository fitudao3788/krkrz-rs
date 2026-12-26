//! 描画の設定 (デバイスコンテキスト) と、それに選ぶペン、ブラシ、フォント。

use tiny_skia::{LineCap, LineJoin, Stroke, StrokeDash, Transform};

use super::surface::{COPY_INK, Clip, Ink};
use crate::{font::FontSpec, plugins::layer_ex_draw::reader::Reader};

/// GDI の色を、不透明な画素の値に直す。
pub fn opaque(color: u32) -> u32 {
    let [red, green, blue, _] = color.to_le_bytes();
    u32::from_le_bytes([blue, green, red, 0xff])
}

#[derive(Clone)]
pub struct Pen {
    pub color: Option<u32>,
    pub stroke: Stroke,
    /// 太さを表示の倍率に合わせず、1 画素で描く。
    pub is_thin: bool,
    /// 1 画素の線の、線と隙間の長さ。
    pub dashes: Vec<u32>,
}

/// 太さに合わせた、線と隙間の長さ。実線なら空。
fn scaled_dashes(style: u32, width: f32) -> Vec<f32> {
    let lengths: &[f32] = match style & 15 {
        1 => &[3.0, 1.0],
        2 => &[1.0, 1.0],
        3 => &[3.0, 1.0, 1.0, 1.0],
        4 => &[3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        _ => &[],
    };
    lengths.iter().map(|length| length * width).collect()
}

impl Pen {
    pub fn solid(color: Option<u32>) -> Self {
        Self::simple(0, 0.0, color.unwrap_or_default()).with_color(color)
    }

    fn with_color(self, color: Option<u32>) -> Self {
        Self { color, ..self }
    }

    /// `CreatePen` のペン。
    fn simple(style: u32, width: f32, color: u32) -> Self {
        const NULL: u32 = 5;
        let dashes: &[u32] = match style & 15 {
            _ if width > 1.0 => &[],
            1 => &[18, 6],
            2 => &[3, 3],
            3 => &[9, 6, 3, 6],
            4 => &[9, 3, 3, 3, 3, 3],
            7 => &[1, 1],
            _ => &[],
        };
        let is_dashed = !dashes.is_empty() && width > 0.0;
        Self {
            color: (style & 15 != NULL).then_some(color),
            stroke: Stroke {
                width,
                line_cap: if is_dashed { LineCap::Butt } else { LineCap::Round },
                line_join: LineJoin::Round,
                dash: if is_dashed {
                    StrokeDash::new(scaled_dashes(style, width), 0.0)
                } else {
                    None
                },
                ..Stroke::default()
            },
            is_thin: width == 0.0,
            dashes: dashes.to_vec(),
        }
    }

    pub fn read(reader: &mut Reader) -> Option<Self> {
        let style = reader.word()?;
        let width = reader.int()? as f32;
        reader.word()?;
        Some(Self::simple(style, width, opaque(reader.word()?)))
    }

    /// `ExtCreatePen` のペン。
    pub fn read_extended(reader: &mut Reader, miter_limit: f32) -> Option<Self> {
        const GEOMETRIC: u32 = 0x1_0000;
        const USER_STYLE: u32 = 7;
        reader.bytes(16)?;
        let style = reader.word()?;
        let width = reader.word()? as f32;
        let _brush = reader.word()?;
        let color = opaque(reader.word()?);
        let _hatch = reader.word()?;
        let lengths: Vec<u32> = (0..reader.word()?)
            .map(|_| reader.word())
            .collect::<Option<_>>()?;
        if style & GEOMETRIC == 0 {
            let mut pen = Self::simple(style, 0.0, color);
            if style & 15 == USER_STYLE {
                pen.dashes = lengths.iter().map(|length| length * 3).collect();
            }
            return Some(pen);
        }
        let mut pen = Self::simple(style, width, color);
        pen.dashes.clear();
        pen.stroke.line_cap = match style >> 8 & 15 {
            1 => LineCap::Square,
            2 => LineCap::Butt,
            _ => LineCap::Round,
        };
        pen.stroke.line_join = match style >> 12 & 15 {
            1 => LineJoin::Bevel,
            2 => LineJoin::Miter,
            _ => LineJoin::Round,
        };
        pen.stroke.miter_limit = miter_limit;
        let mut dashes = if style & 15 == USER_STYLE {
            lengths.iter().map(|length| *length as f32).collect()
        } else {
            scaled_dashes(style, width)
        };
        if dashes.len() % 2 == 1 {
            dashes.extend(dashes.clone());
        }
        if pen.stroke.line_cap != LineCap::Butt {
            // 端の飾りも、線の長さに含める。
            for pair in dashes.as_chunks_mut::<2>().0 {
                let shortened = (pair[0] - width).max(width / 100.0);
                *pair = [shortened, pair[1] + pair[0] - shortened];
            }
        }
        pen.stroke.dash = StrokeDash::new(dashes, 0.0);
        Some(pen)
    }
}

/// 塗りつぶし方。ハッチの線の間の色は、塗るときの設定で決まる。
#[derive(Clone)]
pub enum Brush {
    None,
    Solid(u32),
    Hatch(u32, u32),
    Pattern(std::rc::Rc<krkrz_graphics::Bitmap>),
}

impl Brush {
    pub fn read(reader: &mut Reader) -> Option<Self> {
        let style = reader.word()?;
        let color = opaque(reader.word()?);
        Some(match style {
            0 => Self::Solid(color),
            2 => Self::Hatch(reader.word()?, color),
            _ => Self::None,
        })
    }
}

#[derive(Clone)]
pub struct Font {
    pub spec: FontSpec,
    /// 正なら行の高さ、負なら文字の大きさ。
    pub height: f32,
    /// 度単位で、反時計回り。
    pub angle: f32,
}

/// 輪郭を取り出すときの大きさ。
pub const OUTLINE_SIZE: i32 = 1024;

impl Font {
    pub fn new(face: &str) -> Self {
        Self {
            spec: FontSpec {
                face: face.into(),
                height: OUTLINE_SIZE,
                ..FontSpec::default()
            },
            height: -12.0,
            angle: 0.0,
        }
    }

    pub fn read(reader: &mut Reader) -> Option<Self> {
        const SEMI_BOLD: i32 = 600;
        let height = reader.int()? as f32;
        reader.word()?;
        let angle = reader.int()? as f32 / 10.0;
        reader.word()?;
        let is_bold = reader.int()? >= SEMI_BOLD;
        let flags = reader.bytes(8)?;
        let face: Vec<u16> = (0..32)
            .map_while(|_| reader.short().filter(|unit| *unit != 0))
            .map(|unit| unit as u16)
            .collect();
        let mut font = Self::new(&String::from_utf16_lossy(&face));
        font.spec.bold = is_bold;
        [font.spec.italic, font.spec.underline, font.spec.strikeout] =
            [0, 1, 2].map(|index| flags[index] != 0);
        font.height = if height == 0.0 { -12.0 } else { height };
        font.angle = angle;
        Some(font)
    }
}

pub enum Tool {
    Pen(Pen),
    Brush(Brush),
    Font(Font),
}

impl Tool {
    /// OS があらかじめ用意しているもの。
    pub fn stock(id: u32) -> Option<Self> {
        let gray = |level: u32| Self::Brush(Brush::Solid(0xff00_0000 | (level * 0x1_0101)));
        Some(match id {
            0 | 18 => gray(255),
            1 => gray(0xc0),
            2 => gray(0x80),
            3 => gray(0x40),
            4 => gray(0),
            5 => Self::Brush(Brush::None),
            6 => Self::Pen(Pen::solid(Some(0xffff_ffff))),
            7 | 19 => Self::Pen(Pen::solid(Some(0xff00_0000))),
            8 => Self::Pen(Pen::solid(None)),
            10 | 11 | 16 => Self::Font(Font::new("Courier New")),
            12..=17 => Self::Font(Font::new("Arial")),
            _ => return None,
        })
    }
}

/// 論理座標と、画面の座標の対応の片側。
#[derive(Clone, Copy)]
pub struct Frame {
    pub origin: [f32; 2],
    pub extent: [f32; 2],
}

#[derive(Clone)]
pub struct Context {
    pub pen: Pen,
    pub brush: Brush,
    pub font: Font,
    pub text_color: u32,
    pub back_color: u32,
    pub fills_back: bool,
    pub is_winding: bool,
    pub operation: u8,
    pub text_align: u32,
    pub miter_limit: f32,
    pub map_mode: u32,
    pub window: Frame,
    pub viewport: Frame,
    pub world: Transform,
    pub is_clockwise: bool,
    pub position: [f32; 2],
    pub clip: Clip,
    /// `clip` を置き換えても残る範囲。
    pub outer_clip: Clip,
}

impl Default for Context {
    fn default() -> Self {
        let frame = Frame {
            origin: [0.0; 2],
            extent: [1.0; 2],
        };
        Self {
            pen: Pen::solid(Some(0xff00_0000)),
            brush: Brush::Solid(0xffff_ffff),
            font: Font::new("Arial"),
            text_color: 0xff00_0000,
            back_color: 0xffff_ffff,
            fills_back: true,
            is_winding: false,
            operation: COPY_INK,
            text_align: 0,
            miter_limit: 10.0,
            map_mode: 1,
            window: frame,
            viewport: frame,
            world: Transform::identity(),
            is_clockwise: false,
            position: [0.0; 2],
            clip: None,
            outer_clip: None,
        }
    }
}

impl Context {
    /// 論理座標から、記録したときの画面の座標への変形。`density` は 1 mm あたりの画素数。
    pub fn page(&self, density: [f32; 2]) -> Transform {
        const ISOTROPIC: u32 = 7;
        const ANISOTROPIC: u32 = 8;
        // 1 単位の長さ (mm)。
        let unit = match self.map_mode {
            2 => Some(0.1),
            3 => Some(0.01),
            4 => Some(0.254),
            5 => Some(0.0254),
            6 => Some(25.4 / 1440.0),
            _ => None,
        };
        let scale = match (unit, self.map_mode) {
            (Some(unit), _) => [density[0] * unit, -density[1] * unit],
            (_, ISOTROPIC | ANISOTROPIC) => {
                let rate = |axis: usize| match self.window.extent[axis] {
                    0.0 => 1.0,
                    extent => self.viewport.extent[axis] / extent,
                };
                let (across, down) = (rate(0), rate(1));
                if self.map_mode == ISOTROPIC {
                    let least = across.abs().min(down.abs());
                    [least.copysign(across), least.copysign(down)]
                } else {
                    [across, down]
                }
            }
            _ => [1.0; 2],
        };
        Transform::from_translate(-self.window.origin[0], -self.window.origin[1])
            .post_scale(scale[0], scale[1])
            .post_translate(self.viewport.origin[0], self.viewport.origin[1])
    }

    pub fn ink(&self) -> Option<Ink> {
        Some(match &self.brush {
            Brush::None => return None,
            Brush::Solid(color) => Ink::Solid(*color),
            Brush::Hatch(style, color) => Ink::Hatch {
                style: *style,
                color: *color,
                back: self.fills_back.then_some(self.back_color),
            },
            Brush::Pattern(image) => Ink::Pattern(image.clone()),
        })
    }

    pub fn select(&mut self, tool: &Tool) {
        match tool {
            Tool::Pen(pen) => self.pen = pen.clone(),
            Tool::Brush(brush) => self.brush = brush.clone(),
            Tool::Font(font) => self.font = font.clone(),
        }
    }
}
