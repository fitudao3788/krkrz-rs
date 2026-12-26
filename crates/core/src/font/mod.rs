//! フォントの選択と、文字の形の用意。

mod outline;
mod prerendered;
mod summary;

use std::{cell::RefCell, collections::HashMap, io, rc::Rc};

use krkrz_graphics::{Bitmap, Mask, Rect, color_map::Surface};

pub use outline::Filter;
use outline::{Face, Faces, LoadFont};
use prerendered::PrerenderedFont;

use crate::storage::ReadSeek;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontSpec {
    /// `,` で区切った候補。
    pub face: String,
    pub height: i32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    pub is_file: bool,
    /// 0.1 度単位。
    pub angle: i32,
}

impl Default for FontSpec {
    fn default() -> Self {
        Self {
            face: "ＭＳ Ｐゴシック".into(),
            height: 24,
            bold: false,
            italic: false,
            underline: false,
            strikeout: false,
            is_file: false,
            angle: 0,
        }
    }
}

#[derive(Clone, Copy)]
pub struct LineLayout {
    pub ascent: i32,
    pub bottom: i32,
    pub underline: i32,
    pub strikeout: i32,
    pub thickness: i32,
}

/// 1 文字の形。`left` と `top` は、文字を書く位置から見た画像の左上。
#[derive(Clone)]
pub struct Glyph {
    pub shape: Mask,
    pub left: i32,
    pub top: i32,
    /// 次の文字までの距離。
    pub advance: (i32, i32),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Blur {
    level: i32,
    width: i32,
}

pub struct TextStyle {
    pub color: u32,
    pub opacity: i32,
    pub is_smooth: bool,
    /// 0 なら影を付けない。
    pub shadow_level: i32,
    pub shadow_color: u32,
    pub shadow_width: i32,
    pub shadow_offset: (i32, i32),
}

impl TextStyle {
    /// 影のぼかし方。影がなければ `None`、ぼかさなければ中が `None`。
    fn shadow(&self) -> Option<Option<Blur>> {
        let is_plain = self.shadow_level == 255 && self.shadow_width == 0;
        let blur = (!is_plain).then_some(Blur {
            level: self.shadow_level,
            width: self.shadow_width,
        });
        (self.shadow_level != 0).then_some(blur)
    }
}

/// 描く字形を区別する値。文字の番号、アンチエイリアスの有無、ぼかし。
type GlyphKey = (u16, bool, Option<Blur>);

/// 使う字形の元が決まったフォント。
pub struct Font {
    spec: FontSpec,
    face: Option<Rc<Face>>,
    fallback: Option<Rc<Face>>,
    /// 指定された書体がない。
    is_substituted: bool,
    prerendered: Option<Rc<PrerenderedFont>>,
    glyphs: RefCell<HashMap<GlyphKey, Rc<Glyph>>>,
}

#[derive(Default)]
pub struct Fonts {
    faces: Faces,
    prerendered: RefCell<Vec<(FontSpec, Rc<PrerenderedFont>)>>,
    opened: RefCell<HashMap<FontSpec, Rc<Font>>>,
}

impl Fonts {
    /// フォントファイルを登録し、中のフォントの名前を返す。`load` は、ファイルの中身を読む。
    pub fn add(&self, file_name: &str, file: &mut dyn ReadSeek, load: LoadFont) -> io::Result<Vec<String>> {
        self.opened.borrow_mut().clear();
        self.faces.add(file_name, file, load)
    }

    pub fn names(&self) -> Vec<String> {
        self.faces.names()
    }

    /// `filter` に合う、利用者に選んでもらうための名前。
    pub fn names_for(&self, filter: Filter) -> Vec<String> {
        self.faces.names_for(filter)
    }

    pub fn exists(&self, name: &str) -> bool {
        self.faces.find(name).is_some()
    }

    /// `spec` と同じ指定の文字を、あらかじめ描かれた字形で表示する。
    pub fn map_prerendered(&self, spec: &FontSpec, bytes: Vec<u8>) -> io::Result<()> {
        let font = Rc::new(PrerenderedFont::new(bytes)?);
        self.unmap_prerendered(spec);
        self.prerendered.borrow_mut().push((spec.clone(), font));
        Ok(())
    }

    pub fn unmap_prerendered(&self, spec: &FontSpec) {
        self.prerendered.borrow_mut().retain(|(mapped, _)| mapped != spec);
        self.opened.borrow_mut().remove(spec);
    }

    /// GDI と同じ方法で太字を選んで開く。太字専用の書体がなければ通常の書体を返し、
    /// 2 つ目の値を真にする (呼ぶ側が、横に 1 画素ずらして重ねて描く)。
    pub fn open_gdi(&self, spec: &FontSpec) -> (Rc<Font>, bool) {
        if !spec.bold {
            return (self.open(spec), false);
        }
        let plain = FontSpec {
            bold: false,
            ..spec.clone()
        };
        let mut names = spec.face.split(',').map(str::trim);
        let name = names.find(|name| self.faces.find(name).is_some());
        let Some(bold) = name.and_then(|name| self.faces.find_bold(name)) else {
            return (self.open(&plain), true);
        };
        let font = Font {
            spec: plain,
            is_substituted: false,
            face: Some(bold),
            fallback: self.faces.fallback(),
            prerendered: None,
            glyphs: RefCell::default(),
        };
        (Rc::new(font), false)
    }

    pub fn open(&self, spec: &FontSpec) -> Rc<Font> {
        if let Some(font) = self.opened.borrow().get(spec) {
            return font.clone();
        }
        let mapped = self
            .prerendered
            .borrow()
            .iter()
            .find(|(mapped, _)| mapped == spec)
            .map(|(_, font)| font.clone());
        let mut names = spec.face.split(',').map(str::trim);
        let face = names.find_map(|name| self.faces.find(name));
        let font = Rc::new(Font {
            spec: spec.clone(),
            is_substituted: face.is_none(),
            face: face.or_else(|| self.faces.fallback()),
            fallback: self.faces.fallback(),
            prerendered: mapped,
            glyphs: RefCell::default(),
        });
        let mut opened = self.opened.borrow_mut();
        // 大きさを変えながら使われても、古い字形をため込まないようにする。
        if opened.len() >= 64 {
            opened.clear();
        }
        opened.insert(spec.clone(), font.clone());
        font
    }
}

/// 指定された書体がないときの、文字の上端から基準線までの、大きさに対する割合。原作の環境で代わりに使われる ＭＳ Ｐゴシックの値。
const SUBSTITUTE_ASCENT: (i32, i32) = (220, 256);

/// 距離の近似値。原作のぼかしの形に合わせる。
fn distance(x: i32, y: i32) -> i32 {
    let (x, y) = (x.abs(), y.abs());
    let (long, short) = (x.max(y), x.min(y));
    let part = short + (short >> 1);
    long - (long >> 5) - (long >> 7) + (part >> 2) + (part >> 6)
}

impl Glyph {
    fn blurred(&self, Blur { level, width }: Blur) -> Self {
        if width == 0 {
            let mut shape = self.shape.clone();
            shape
                .pixels_mut()
                .iter_mut()
                .for_each(|value| *value = ((i32::from(*value) * level) >> 8).clamp(0, 255) as u8);
            return Self { shape, ..*self };
        }
        let radius = width.abs();
        let points: Vec<_> = (-radius..=radius)
            .flat_map(|y| (-radius..=radius).map(move |x| (x, y, radius - distance(x, y) + 1)))
            .filter(|&(_, _, weight)| weight > 0)
            .collect();
        let unit = (1 << 18) / points.iter().map(|&(_, _, weight)| weight).sum::<i32>().max(1);
        let (columns, rows) = (self.shape.width(), self.shape.height());
        let mut shape = Mask::new(columns + radius * 2, rows + radius * 2, 0);
        for (x, y, weight) in points {
            let strength = (i64::from(weight) * i64::from(unit) * i64::from(level)) >> 8;
            shape.combine(
                x + radius,
                y + radius,
                &self.shape,
                self.shape.bounds(),
                |dest, source| {
                    for (dest, source) in dest.iter_mut().zip(source) {
                        *dest = (i64::from(*dest) + ((i64::from(*source) * strength) >> 18)).min(255) as u8;
                    }
                },
            );
        }
        Self {
            shape,
            left: self.left - width,
            top: self.top - width,
            advance: self.advance,
        }
    }

    fn add_line(&mut self, top: i32, thickness: i32) {
        let area = Rect::new(0, top, self.advance.0, thickness);
        let old = Rect::new(self.left, self.top, self.shape.width(), self.shape.height());
        let bounds = if old.is_empty() { area } else { old.union(&area) };
        let mut shape = Mask::new(bounds.width(), bounds.height(), 0);
        shape.copy(
            old.left - bounds.left,
            old.top - bounds.top,
            &self.shape,
            self.shape.bounds(),
        );
        shape.fill(area.offset(-bounds.left, -bounds.top), 255);
        (self.shape, self.left, self.top) = (shape, bounds.left, bounds.top);
    }
}

impl Font {
    fn size(&self) -> i32 {
        self.spec.height.abs()
    }

    fn radian(&self) -> f64 {
        f64::from(self.spec.angle).to_radians() / 10.0
    }

    pub fn ascent(&self) -> i32 {
        match &self.face {
            Some(face) if !self.is_substituted => face.ascent(self.size()),
            _ => self.substitute_ascent(),
        }
    }

    /// GDI+ で描くときの `ascent`。
    pub fn line_ascent(&self) -> i32 {
        match &self.face {
            Some(face) if !self.is_substituted => face.line_ascent(self.size()),
            _ => self.substitute_ascent(),
        }
    }

    /// 行の下端と下線、取り消し線の、行の上端からの位置と、線の太さ。
    pub fn line_layout(&self) -> LineLayout {
        let ascent = self.line_ascent();
        let Some(face) = &self.face else {
            return LineLayout {
                ascent,
                bottom: self.size(),
                underline: self.size(),
                strikeout: self.size() / 2,
                thickness: (self.size() / 16).max(1),
            };
        };
        let (underline, strikeout, thickness) = face.lines(self.size());
        LineLayout {
            ascent,
            bottom: face.line_bottom(self.size()),
            underline,
            strikeout,
            thickness,
        }
    }

    /// 代わりの書体は OS ごとに違うので、文字の位置が変わらないようにする。
    fn substitute_ascent(&self) -> i32 {
        self.size() * SUBSTITUTE_ASCENT.0 / SUBSTITUTE_ASCENT.1
    }

    /// 文字を書く位置から、字形の基準の位置までの距離。
    pub fn ascent_offset(&self) -> (i32, i32) {
        let across = self.radian() + std::f64::consts::FRAC_PI_2;
        let ascent = f64::from(self.ascent());
        ((-across.cos() * ascent) as i32, (across.sin() * ascent) as i32)
    }

    fn draw(&self, code: u16, is_smooth: bool) -> Glyph {
        if let Some(mut glyph) = self.prerendered.as_ref().and_then(|font| font.glyph(code)) {
            let (left, top) = self.ascent_offset();
            glyph.left += left;
            glyph.top += top;
            return glyph;
        }
        let faces = [&self.face, &self.fallback];
        let drawn = faces
            .into_iter()
            .flatten()
            .find_map(|face| face.glyph(code, &self.spec, self.ascent(), is_smooth));
        let mut glyph = drawn.unwrap_or_else(|| Glyph {
            shape: Mask::new(0, 0, 0),
            left: 0,
            top: 0,
            advance: (self.size() / 2, 0),
        });
        let advance = glyph.advance.0;
        if let Some(face) = &self.face {
            let (underline, strikeout, thickness) = face.lines(self.size());
            if self.spec.underline {
                glyph.add_line(underline, thickness);
            }
            if self.spec.strikeout {
                glyph.add_line(strikeout, thickness);
            }
        }
        glyph.advance = match self.spec.angle {
            0 => (advance, 0),
            2700 => (0, advance),
            _ => {
                let (sin, cos) = self.radian().sin_cos();
                (
                    (cos * f64::from(advance)) as i32,
                    (-sin * f64::from(advance)) as i32,
                )
            }
        };
        glyph
    }

    fn cached(&self, code: u16, is_smooth: bool, blur: Option<Blur>) -> Rc<Glyph> {
        let key = (code, is_smooth, blur);
        if let Some(glyph) = self.glyphs.borrow().get(&key) {
            return glyph.clone();
        }
        let glyph = Rc::new(match blur {
            None => self.draw(code, is_smooth),
            Some(blur) => self.cached(code, is_smooth, None).blurred(blur),
        });
        self.glyphs.borrow_mut().insert(key, glyph.clone());
        glyph
    }

    pub fn glyph(&self, code: u16) -> Rc<Glyph> {
        self.cached(code, true, None)
    }

    /// 1 文字分の送り幅。
    fn advance(&self, code: u16) -> i32 {
        if let Some(width) = self.prerendered.as_ref().and_then(|font| font.width(code)) {
            return width;
        }
        let faces = [&self.face, &self.fallback];
        faces
            .into_iter()
            .flatten()
            .find_map(|face| face.advance(code, &self.spec))
            .unwrap_or(self.size() / 2)
    }

    /// 文字列の輪郭と、その幅。
    pub fn outline(&self, text: &[u16], (left, top): (f32, f32)) -> (tiny_skia::PathBuilder, f32) {
        let mut builder = tiny_skia::PathBuilder::new();
        let mut x = left;
        let baseline = top + self.line_ascent() as f32;
        for &code in text {
            let faces = [&self.face, &self.fallback];
            let next = faces
                .into_iter()
                .flatten()
                .find_map(|face| face.append_outline(code, &self.spec, (x, baseline), &mut builder));
            x = next.unwrap_or(x + self.size() as f32 / 2.0);
        }
        (builder, x - left)
    }

    /// 傾けない状態での幅と高さ。
    pub fn text_size(&self, text: &[u16]) -> (i32, i32) {
        (text.iter().map(|&code| self.advance(code)).sum(), self.size())
    }

    /// 実際に描かれる範囲。
    pub fn text_bounds(&self, text: &[u16]) -> Rect {
        let mut position = 0;
        let mut bounds: Option<Rect> = None;
        for &code in text {
            let glyph = self.glyph(code);
            let area = Rect::new(
                position + glyph.left,
                glyph.top,
                glyph.shape.width(),
                glyph.shape.height(),
            );
            bounds = Some(bounds.map_or(area, |bounds| bounds.union(&area)));
            position += glyph.advance.0;
        }
        bounds.unwrap_or_default()
    }

    /// 外から渡された 1 文字を描く。描いた範囲を返す。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_glyph(
        &self,
        target: &mut Bitmap,
        clip: Rect,
        (x, y): (i32, i32),
        glyph: &Glyph,
        style: &TextStyle,
        surface: Surface,
    ) -> Rect {
        let (left, top) = self.ascent_offset();
        let mut drawn = Rect::default();
        let mut draw = |glyph: &Glyph, (x, y): (i32, i32), color: u32| {
            let (x, y) = (x + left + glyph.left, y + top + glyph.top);
            target.draw_shape(x, y, &glyph.shape, clip, color, style.opacity, surface);
            drawn = drawn.union(&Rect::new(x, y, glyph.shape.width(), glyph.shape.height()));
        };
        if let Some(blur) = style.shadow() {
            let shadow = blur.map_or_else(|| glyph.clone(), |blur| glyph.blurred(blur));
            draw(
                &shadow,
                (x + style.shadow_offset.0, y + style.shadow_offset.1),
                style.shadow_color,
            );
        }
        draw(glyph, (x, y), style.color);
        drawn.intersect(&clip)
    }

    /// 影をすべて描いてから、文字を重ねる。描いた範囲を返す。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &self,
        target: &mut Bitmap,
        clip: Rect,
        (mut x, mut y): (i32, i32),
        text: &[u16],
        style: &TextStyle,
        surface: Surface,
    ) -> Rect {
        let mut drawn = Rect::default();
        let mut placed = Vec::with_capacity(text.len());
        for &code in text {
            let glyph = self.cached(code, style.is_smooth, None);
            let advance = glyph.advance;
            placed.push((code, x, y, glyph));
            x += advance.0;
            y += if self.spec.angle < 1800 {
                -advance.1.abs()
            } else {
                advance.1.abs()
            };
        }
        let mut draw = |glyph: &Glyph, x: i32, y: i32, color: u32| {
            let (x, y) = (x + glyph.left, y + glyph.top);
            target.draw_shape(x, y, &glyph.shape, clip, color, style.opacity, surface);
            drawn = drawn.union(&Rect::new(x, y, glyph.shape.width(), glyph.shape.height()));
        };
        if let Some(blur) = style.shadow() {
            for (code, x, y, _) in &placed {
                let shadow = self.cached(*code, style.is_smooth, blur);
                draw(
                    &shadow,
                    x + style.shadow_offset.0,
                    y + style.shadow_offset.1,
                    style.shadow_color,
                );
            }
        }
        for (_, x, y, glyph) in &placed {
            draw(glyph, *x, *y, style.color);
        }
        drawn.intersect(&clip)
    }
}
