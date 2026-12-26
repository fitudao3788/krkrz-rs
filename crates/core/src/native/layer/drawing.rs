//! レイヤーの画像に描く関数。

use std::rc::Rc;

use krkrz_graphics::{
    Bitmap, Blend, Mask, Matrix, Method, Rect,
    affine::{Affine, Transformed, can_smooth},
    color_map::Surface,
};
use krkrz_tjs2::{Call, Error, Object, Result, Value};

use super::{DrawFace, Layer, LayerType, canvas::TransformSource, not_drawable};
use crate::{
    engine::engine,
    font::{Glyph, TextStyle},
    native::bitmap::ScriptBitmap,
};

/// 描く元の画像。
pub struct Source {
    pub image: Bitmap,
    /// 重ね方が指定されないときに使う種類。
    pub kind: LayerType,
}

pub fn layer(value: &Value) -> Result<Rc<Layer>> {
    value
        .as_object()
        .and_then(Object::native::<Layer>)
        .ok_or_else(|| Error::message("Layer クラスのオブジェクトを指定してください"))
}

pub fn source(value: &Value) -> Result<Source> {
    let object = value.as_object();
    let image = object.and_then(|object| {
        if let Some(layer) = object.native::<Layer>() {
            return Some(Source {
                image: layer.image()?,
                kind: layer.kind(),
            });
        }
        object.native::<ScriptBitmap>().map(|bitmap| Source {
            image: bitmap.image(),
            kind: LayerType::ALPHA,
        })
    });
    image.ok_or_else(|| Error::message("Layer か Bitmap クラスのオブジェクトを指定してください"))
}

/// 位置と大きさを表す 4 つの引数。
pub fn area(call: &Call, start: usize) -> Result<Rect> {
    Ok(Rect::new(
        call.get(start)?,
        call.get(start + 1)?,
        call.get(start + 2)?,
        call.get(start + 3)?,
    ))
}

/// 変形後の位置を表す、`index` から 6 つの引数。`is_matrix` なら変換行列。
pub fn corners(call: &Call, index: usize, source: Rect, is_matrix: bool) -> Result<[(f64, f64); 3]> {
    let value = |offset: usize| call.get::<f64>(index + offset);
    let values = [value(0)?, value(1)?, value(2)?, value(3)?, value(4)?, value(5)?];
    if is_matrix {
        let [a, b, c, d, tx, ty] = values;
        return Ok(Matrix { a, b, c, d, tx, ty }.corners(source.width(), source.height()));
    }
    let [x0, y0, x1, y1, x2, y2] = values;
    Ok([(x0, y0), (x1, y1), (x2, y2)])
}

pub fn stretch_option(call: &Call, index: usize, kind: i64) -> Result<f64> {
    // 三次補間は、鋭さを省略すると -1 になる。
    call.get_or(index, if matches!(kind & 0xffff, 3 | 5) { -1.0 } else { 0.0 })
}

/// スクリプトが配列で渡す文字の形。
pub enum ScriptGlyph {
    Shape(Glyph),
    /// 色の付いた文字。
    Picture {
        image: Bitmap,
        left: i32,
        top: i32,
    },
}

/// `[幅, 高さ, 左端, 上端, 送り幅, 送り高さ, 送り, 画素, 階調の数]` の配列を読む。
pub fn script_glyph(value: &Value) -> Result<ScriptGlyph> {
    let broken = || Error::message("drawGlyph に渡す配列が正しくありません");
    let items = value
        .as_object()
        .and_then(Object::items)
        .ok_or_else(broken)?
        .borrow()
        .clone();
    let number = |index: usize| {
        items
            .get(index)
            .ok_or_else(broken)?
            .int()
            .map(|value| value as i32)
    };
    let Some(Value::Octet(bytes)) = items.get(7) else {
        return Err(broken());
    };
    let (width, height, left, top) = (number(0)?, number(1)?, number(2)?, -number(3)?);
    let colors = items.get(8).map_or(Ok(256), Value::int)?;
    let count = (width.max(0) as usize)
        .checked_mul(height.max(0) as usize)
        .ok_or_else(broken)?;
    if colors > 256 {
        let pixels: Vec<u32> = bytes
            .as_chunks()
            .0
            .iter()
            .take(count)
            .map(|&pixel| u32::from_le_bytes(pixel))
            .collect();
        let is_whole = pixels.len() == count;
        let image = is_whole
            .then(|| Bitmap::from_pixels(width.max(0), height.max(0), pixels))
            .ok_or_else(broken)?;
        return Ok(ScriptGlyph::Picture { image, left, top });
    }
    let brightest = (colors - 1).max(1);
    let pixels: Vec<u8> = bytes
        .iter()
        .take(count)
        .map(|&level| (i64::from(level) * 255 / brightest).min(255) as u8)
        .collect();
    let is_whole = pixels.len() == count;
    let shape = is_whole
        .then(|| Mask::from_pixels(width.max(0), height.max(0), pixels))
        .ok_or_else(broken)?;
    Ok(ScriptGlyph::Shape(Glyph {
        shape,
        left,
        top,
        advance: (number(4)?, number(5)?),
    }))
}

impl Layer {
    /// 描ける範囲と `area` の重なりが、画像の全体になる。
    fn covers_image(&self, area: Rect) -> bool {
        area.intersect(&self.clip.get())
            .contains_rect(&self.image_bounds())
    }

    pub(crate) fn fill_rect(&self, area: Rect, color: u32) -> Result<()> {
        let hold_alpha = self.hold_alpha.get();
        match self.draw_face() {
            DrawFace::Province => {
                self.edit_province(|province, clip| province.fill(area.intersect(&clip), color as u8))
            }
            face @ (DrawFace::Opaque | DrawFace::Alpha | DrawFace::AddAlpha)
                if !(face == DrawFace::Opaque && hold_alpha)
                    && self.image.bounds().is_some()
                    && self.covers_image(area) =>
            {
                self.image.fill(color);
                self.image_changed(self.clip.get());
                Ok(())
            }
            face => self.edit_image(|image, clip| {
                let area = area.intersect(&clip);
                match face {
                    DrawFace::Mask => image.fill_alpha(area, color as u8),
                    DrawFace::Opaque if hold_alpha => image.fill_color(area, color, 255),
                    _ => image.fill(area, color),
                }
                area
            }),
        }
    }

    pub(crate) fn color_rect(&self, area: Rect, color: u32, opacity: i32) -> Result<()> {
        match self.draw_face() {
            DrawFace::Province => {
                self.edit_province(|province, clip| province.fill(area.intersect(&clip), color as u8))
            }
            DrawFace::AddAlpha if opacity < 0 => {
                Err(Error::message("この描画方式では、負の不透明度は使えません"))
            }
            face => self.edit_image(|image, clip| {
                let area = area.intersect(&clip);
                match face {
                    DrawFace::Mask => image.fill_alpha(area, color as u8),
                    DrawFace::Alpha if opacity > 0 => image.fill_over(area, color, opacity),
                    DrawFace::Alpha => image.remove_opacity(area, -opacity),
                    DrawFace::AddAlpha => image.fill_over_add_alpha(area, color, opacity),
                    _ => image.fill_color(area, color, opacity),
                }
                area
            }),
        }
    }

    pub(super) fn copy_rect(&self, call: &Call) -> Result<()> {
        let (x, y) = (call.get(0)?, call.get(1)?);
        let from = area(call, 3)?;
        if self.draw_face() == DrawFace::Province {
            let province = call
                .arg(2)
                .as_object()
                .and_then(Object::native::<Layer>)
                .and_then(|layer| layer.province());
            return self.edit_province(|own, clip| match province {
                Some(province) => {
                    let (place, left, top) = own.clip(x, y, &province.bounds(), from);
                    let shown = place.intersect(&clip);
                    let from = shown.offset(left - place.left, top - place.top);
                    own.copy(shown.left, shown.top, &province, from);
                }
                None => own.fill(Rect::new(x, y, from.width(), from.height()).intersect(&clip), 0),
            });
        }
        let source = source(call.arg(2))?.image;
        self.copy_image(x, y, &source, from)
    }

    pub(crate) fn copy_image(&self, x: i32, y: i32, source: &Bitmap, from: Rect) -> Result<()> {
        let (face, hold_alpha) = (self.draw_face(), self.hold_alpha.get());
        self.edit_image(|image, clip| {
            let part = from
                .intersect(&source.bounds())
                .intersect(&clip.offset(from.left - x, from.top - y));
            let (left, top) = (x + part.left - from.left, y + part.top - from.top);
            match face {
                DrawFace::Mask => image.copy_alpha(left, top, source, part),
                DrawFace::Opaque if hold_alpha => {
                    image.draw(left, top, source, part, Blend::new(Method::Copy, 255, true))
                }
                _ => image.copy(left, top, source, part),
            }
            Rect::new(left, top, part.width(), part.height())
        })
    }

    pub(crate) fn blend(&self, source: &Source, mode: i64, opacity: i32) -> Result<Blend> {
        let surface = self.draw_surface()?;
        let kind = if mode == 128 { source.kind } else { LayerType(mode) };
        let holds = matches!(surface, Surface::Opaque { hold_alpha } if hold_alpha)
            || !matches!(surface, Surface::Opaque { .. });
        Ok(Blend::new(kind.method(surface), opacity, holds))
    }

    pub(super) fn operate_rect(&self, call: &Call) -> Result<()> {
        let source = source(call.arg(2))?;
        let from = area(call, 3)?;
        let blend = self.blend(&source, call.get_or(7, 128)?, call.get_or(8, 255)?)?;
        self.draw_image((call.get(0)?, call.get(1)?), &source.image, from, blend)
    }

    pub(crate) fn draw_image(
        &self,
        (x, y): (i32, i32),
        source: &Bitmap,
        from: Rect,
        blend: Blend,
    ) -> Result<()> {
        self.edit_image(|image, clip| {
            let part = from
                .intersect(&source.bounds())
                .intersect(&clip.offset(from.left - x, from.top - y));
            let (left, top) = (x + part.left - from.left, y + part.top - from.top);
            image.draw(left, top, source, part, blend);
            Rect::new(left, top, part.width(), part.height())
        })
    }

    pub(crate) fn draw_glyph(
        &self,
        position: (i32, i32),
        glyph: &ScriptGlyph,
        style: &TextStyle,
    ) -> Result<()> {
        let surface = self.draw_surface()?;
        let font = engine().fonts.open(&self.font.borrow().borrow());
        match glyph {
            ScriptGlyph::Shape(glyph) => {
                self.edit_image(|image, clip| font.draw_glyph(image, clip, position, glyph, style, surface))
            }
            ScriptGlyph::Picture { image, left, top } => {
                let (x, y) = font.ascent_offset();
                let source = Source {
                    image: image.clone(),
                    kind: LayerType::ALPHA,
                };
                let blend = self.blend(&source, LayerType::ALPHA.0, style.opacity)?;
                self.draw_image(
                    (position.0 + left + x, position.1 + top + y),
                    image,
                    image.bounds(),
                    blend,
                )
            }
        }
    }

    fn copy_blend(&self) -> Result<Blend> {
        let holds = matches!(self.draw_surface()?, Surface::Opaque { hold_alpha: true });
        Ok(Blend::new(Method::Copy, 255, holds))
    }

    pub(crate) fn stretch(
        &self,
        dest: Rect,
        source: &Bitmap,
        from: Rect,
        blend: Blend,
        kind: i64,
        option: f64,
    ) -> Result<()> {
        self.edit_image(|image, clip| {
            image.draw_stretched(clip, dest, source, from, blend, kind, option);
            let (left, right) = (dest.left.min(dest.right), dest.left.max(dest.right));
            let (top, bottom) = (dest.top.min(dest.bottom), dest.top.max(dest.bottom));
            Rect::new(left, top, right - left, bottom - top).intersect(&clip)
        })
    }

    pub(super) fn stretch_copy(&self, call: &Call) -> Result<()> {
        let source = source(call.arg(4))?;
        let kind = call.get_or(9, 0)?;
        self.stretch(
            area(call, 0)?,
            &source.image,
            area(call, 5)?,
            self.copy_blend()?,
            kind,
            stretch_option(call, 10, kind)?,
        )
    }

    pub(super) fn operate_stretch(&self, call: &Call) -> Result<()> {
        let source = source(call.arg(4))?;
        let kind = call.get_or(11, 0)?;
        let blend = self.blend(&source, call.get_or(9, 128)?, call.get_or(10, 255)?)?;
        self.stretch(
            area(call, 0)?,
            &source.image,
            area(call, 5)?,
            blend,
            kind,
            stretch_option(call, 12, kind)?,
        )
    }

    pub(crate) fn affine(
        &self,
        source: impl Into<TransformSource>,
        from: Rect,
        corners: [(f64, f64); 3],
        blend: Blend,
        kind: i64,
        clears: bool,
    ) -> Result<()> {
        let source = source.into();
        let affine = Affine {
            corners,
            is_smooth: kind & 0xffff != 0 && can_smooth(&blend),
            beyond_area: kind & 0x1_0000 != 0,
            clear: clears.then(|| self.neutral_color.get()),
        };
        if clears && blend.is_plain_copy() && self.covers_image(self.clip.get()) {
            let bounds = self.image.bounds().ok_or_else(not_drawable)?;
            let clear = self.neutral_color.get();
            self.image.transform(source, move |source| {
                Transformed::new(bounds, source, from, &affine, clear)
            });
            self.image_changed(self.clip.get());
            return Ok(());
        }
        self.edit_image(|image, clip| {
            let drawn = image.draw_affine(clip, source.bitmap(), from, &affine, blend);
            if clears { clip } else { drawn }
        })
    }

    pub(super) fn affine_copy(&self, call: &Call) -> Result<()> {
        let layer = call.arg(0).as_object().and_then(Object::native::<Layer>);
        let source = match layer.and_then(|layer| layer.image.loading()) {
            Some(loading) => TransformSource::Loading(loading),
            None => TransformSource::Ready(source(call.arg(0))?.image),
        };
        let from = area(call, 1)?;
        let clears = call.arg(13).truthy();
        self.affine(
            source,
            from,
            corners(call, 6, from, call.arg(5).truthy())?,
            self.copy_blend()?,
            call.get_or(12, 0)?,
            clears,
        )
    }

    pub(super) fn operate_affine(&self, call: &Call) -> Result<()> {
        let source = source(call.arg(0))?;
        let from = area(call, 1)?;
        let blend = self.blend(&source, call.get_or(12, 128)?, call.get_or(13, 255)?)?;
        self.affine(
            &source.image,
            from,
            corners(call, 6, from, call.arg(5).truthy())?,
            blend,
            call.get_or(14, 0)?,
            false,
        )
    }

    pub(super) fn piled_copy(&self, x: i32, y: i32, source: &Layer, from: Rect) -> Result<()> {
        source.call_paint()?;
        let mut image = source.complete(source.bounds());
        // 不透明なレイヤーのアルファ値は、重ねた後では意味を持たない。
        if source.kind.get() == LayerType::OPAQUE {
            image
                .pixels_mut()
                .iter_mut()
                .for_each(|pixel| *pixel |= 0xff00_0000);
        }
        self.edit_image(|own, clip| {
            let part = from
                .intersect(&image.bounds())
                .intersect(&clip.offset(from.left - x, from.top - y));
            let (left, top) = (x + part.left - from.left, y + part.top - from.top);
            own.copy(left, top, &image, part);
            Rect::new(left, top, part.width(), part.height())
        })
    }

    /// 枠の 1 画素で伸ばす範囲と余白を示した画像を、レイヤー全体に広げて描く。余白を返す。
    pub(super) fn copy_nine_patch(&self, source: &Bitmap) -> Result<Option<Rect>> {
        let (width, height) = (source.width(), source.height());
        if width < 3 || height < 3 {
            return Ok(None);
        }
        let is_marked = |x: i32, y: i32| {
            source
                .get(x, y)
                .is_some_and(|pixel| pixel >> 24 != 0 && pixel & 0x00ff_ffff == 0)
        };
        let range = |length: i32, is_marked: &dyn Fn(i32) -> bool| {
            let first = (1..length - 1).find(|&at| is_marked(at))?;
            let end = (first..length - 1)
                .find(|&at| !is_marked(at))
                .unwrap_or(length - 1);
            Some((first - 1, end - 1))
        };
        let Some((left, right)) = range(width, &|x| is_marked(x, 0)) else {
            return Ok(None);
        };
        let Some((top, bottom)) = range(height, &|y| is_marked(0, y)) else {
            return Ok(None);
        };
        let margin_x = range(width, &|x| is_marked(x, height - 1)).unwrap_or((left, right));
        let margin_y = range(height, &|y| is_marked(width - 1, y)).unwrap_or((top, bottom));
        let (inner_width, inner_height) = (width - 2, height - 2);
        let blend = self.copy_blend()?;
        self.edit_image(|image, clip| {
            let (own_width, own_height) = (image.width(), image.height());
            let columns = [
                (0, left, 0, left),
                (left, right, left, own_width - (inner_width - right)),
                (right, inner_width, own_width - (inner_width - right), own_width),
            ];
            let rows = [
                (0, top, 0, top),
                (top, bottom, top, own_height - (inner_height - bottom)),
                (
                    bottom,
                    inner_height,
                    own_height - (inner_height - bottom),
                    own_height,
                ),
            ];
            for (from_top, from_bottom, to_top, to_bottom) in rows {
                for (from_left, from_right, to_left, to_right) in columns {
                    let from = Rect::new(
                        from_left + 1,
                        from_top + 1,
                        from_right - from_left,
                        from_bottom - from_top,
                    );
                    let dest = Rect::new(to_left, to_top, to_right - to_left, to_bottom - to_top);
                    image.draw_stretched(clip, dest, source, from, blend, 2, 0.0);
                }
            }
            clip
        })?;
        Ok(Some(Rect::new(
            margin_x.0,
            margin_y.0,
            inner_width - margin_x.1 - margin_x.0,
            inner_height - margin_y.1 - margin_y.0,
        )))
    }

    /// 不透明度の持ち方を、`from` から今の種類に合わせて変える。
    pub(super) fn convert_type(&self, from: i64) -> Result<()> {
        let to = self.draw_face();
        let is_from_add_alpha = from == 4;
        self.edit_image(|image, _| {
            match (is_from_add_alpha, to) {
                (true, DrawFace::Alpha) => image.unpremultiply(),
                (false, DrawFace::AddAlpha) => image.premultiply(),
                _ => {}
            }
            image.bounds()
        })
    }

    pub(super) fn pixel(&self, x: i32, y: i32) -> Result<u32> {
        let image = self.image.borrow();
        let image = image.as_ref().ok_or_else(not_drawable)?;
        image
            .get(x, y)
            .ok_or_else(|| Error::message("画像の範囲の外です"))
    }

    pub(super) fn set_pixel(&self, x: i32, y: i32, change: impl FnOnce(u32) -> u32) -> Result<()> {
        self.edit_image(|image, clip| {
            if !clip.contains(x, y) {
                return Rect::default();
            }
            let pixel = image.get(x, y).unwrap_or(0);
            image.set(x, y, change(pixel));
            Rect::new(x, y, 1, 1)
        })
    }
}
