//! 重ねる前の、レイヤー 1 枚分の画像。

use super::{
    Compositor,
    blend::{Mode, Paint, alphas, apply_mask, to_byte},
    color::read_color,
    gradient::GradientFill,
    pattern::PatternFill,
    plane::{Plane, box_radii},
};
use crate::{
    Bitmap, Rect,
    psd::{
        Descriptor, Layer, LayerKind, LayerMask, Part,
        layer::{MASK, REAL_MASK},
        path::{Path, View},
        shape::{FillKind, GRADIENT, PATTERN, SOLID, ShapeStroke},
    },
};

#[derive(Clone)]
pub struct Surface {
    pub image: Bitmap,
    pub place: (i32, i32),
    /// 塗りの透明さを含まない形。画像の不透明度と違うときにある。
    pub shape: Option<Vec<u8>>,
}

impl Surface {
    /// 塗りの透明さを含まない、形が覆う割合。
    pub fn cover(&self) -> Vec<u8> {
        self.shape.clone().unwrap_or_else(|| alphas(&self.image))
    }

    /// 形を、文書の大きさに広げる。
    pub fn spread_cover(&self, bounds: Rect) -> Vec<u8> {
        spread(
            &self.cover(),
            self.image.bounds().offset(self.place.0, self.place.1),
            bounds,
        )
    }

    pub fn spread_alphas(&self, bounds: Rect) -> Vec<u8> {
        let area = self.image.bounds().offset(self.place.0, self.place.1);
        spread(&alphas(&self.image), area, bounds)
    }
}

/// `area` にある値を、`bounds` の大きさに広げる。
fn spread(values: &[u8], area: Rect, bounds: Rect) -> Vec<u8> {
    let mut result = vec![0; bounds.width() as usize * bounds.height() as usize];
    let shared = area.intersect(&bounds);
    for y in shared.top..shared.bottom {
        let from = (y - area.top) as usize * area.width() as usize + (shared.left - area.left) as usize;
        let to = y as usize * bounds.width() as usize + shared.left as usize;
        let count = shared.width() as usize;
        result[to..to + count].copy_from_slice(&values[from..from + count]);
    }
    result
}

fn bytes(values: &[f32]) -> Vec<u8> {
    values.iter().map(|value| to_byte(*value)).collect()
}

/// マスクの薄め方。`density` が小さいほど、隠れるところが見えるようになる。
fn thin(mask: &mut [u8], density: Option<u8>) {
    let density = u32::from(density.unwrap_or(255));
    if density < 255 {
        for value in mask {
            *value = (255 - (u32::from(255 - *value) * density + 127) / 255) as u8;
        }
    }
}

fn feather(mask: &mut Vec<u8>, width: usize, size: Option<f64>) {
    if let Some(size) = size.filter(|size| *size > 0.0) {
        let mut plane = Plane::new(width, 0);
        plane.values = mask.iter().map(|value| f32::from(*value) / 255.0).collect();
        plane.blur(box_radii(size), None);
        *mask = bytes(&plane.values);
    }
}

/// 2 つのマスクを合わせる。
pub fn join_masks(one: Option<Vec<u8>>, other: Option<Vec<u8>>) -> Option<Vec<u8>> {
    match (one, other) {
        (Some(one), Some(other)) => {
            let values = one.iter().zip(&other);
            Some(
                values
                    .map(|(one, other)| ((u32::from(*one) * u32::from(*other) + 127) / 255) as u8)
                    .collect(),
            )
        }
        (one, other) => one.or(other),
    }
}

/// 塗りつぶしの中身。
struct Content {
    kind: FillKind,
    info: Descriptor,
}

impl Content {
    fn of(layer: &Layer) -> Option<Self> {
        let kinds = [SOLID, GRADIENT, PATTERN].into_iter();
        let mut contents = kinds.filter_map(|kind| {
            Some(Self {
                kind,
                info: layer.descriptor(&kind, 4)?,
            })
        });
        contents.next().or_else(|| {
            let kind = layer.block(b"vscg")?.content.first_chunk()?;
            Some(Self {
                kind: *kind,
                info: layer.descriptor(b"vscg", 8)?,
            })
        })
    }
}

impl Compositor<'_> {
    /// レイヤーで使うマスクの、範囲、外の値、成分の番号。
    fn mask_source(layer: &Layer) -> Option<(Rect, u8, i16)> {
        let mask = layer.mask.as_ref()?;
        let has = |id: i16| {
            let mut channels = layer.channels.iter();
            channels.any(|channel| channel.id == id && !channel.content.is_empty())
        };
        /// 描かれたマスクではなく、パスから作られたもの。
        const RENDERED: u8 = 8;
        match mask.real {
            Some(real) if has(REAL_MASK) => {
                (real.flags & LayerMask::DISABLED == 0).then_some((real.area, real.outside, REAL_MASK))
            }
            _ => (has(MASK) && mask.flags & (LayerMask::DISABLED | RENDERED) == 0).then_some((
                mask.area,
                mask.outside,
                MASK,
            )),
        }
    }

    /// 利用者が描いたマスク。`area` の分を返す。
    pub fn user_mask(&self, layer: &Layer, area: Rect) -> Option<Vec<u8>> {
        let (place, outside, id) = Self::mask_source(layer)?;
        let strength = layer.mask.as_ref()?.user;
        let is_blurred = strength.feather.is_some_and(|feather| feather > 0.0);
        if place.is_empty() && outside == 255 && !is_blurred && strength.density.unwrap_or(255) == 255 {
            return None;
        }
        let width = area.width() as usize;
        let mut mask = vec![outside; width * area.height() as usize];
        let shared = area.intersect(&place);
        if let (false, Ok(Some(values))) = (shared.is_empty(), self.psd.layer_plane(layer, id)) {
            for y in shared.top..shared.bottom {
                let from =
                    (y - place.top) as usize * place.width() as usize + (shared.left - place.left) as usize;
                let to = (y - area.top) as usize * width + (shared.left - area.left) as usize;
                let count = shared.width() as usize;
                mask[to..to + count].copy_from_slice(&values[from..from + count]);
            }
        }
        feather(&mut mask, width, strength.feather);
        thin(&mut mask, strength.density);
        Some(mask)
    }

    /// 使われているシェイプの線。
    fn stroke_of(&self, layer: &Layer) -> Option<ShapeStroke> {
        let stroke = self.psd.shape(layer)?.stroke?;
        (stroke.is_enabled && stroke.style.width > 0.0).then_some(stroke)
    }

    /// パスによるマスク。
    pub fn vector_mask(&self, layer: &Layer, area: Rect) -> Option<Vec<u8>> {
        let mask = layer.vector_mask().filter(|mask| !mask.is_disabled())?;
        let path = self.psd.layer_path(layer)?;
        let view = View::from(area);
        let mut cover = bytes(&path.fill(view));
        if let Some(stroke) = self.stroke_of(layer) {
            for (value, line) in cover.iter_mut().zip(bytes(&path.stroke(view, &stroke.style))) {
                *value = line.max(*value);
            }
        }
        if mask.is_inverted() {
            cover.iter_mut().for_each(|value| *value = 255 - *value);
        }
        let strength = layer.mask.as_ref().map(|mask| mask.vector).unwrap_or_default();
        feather(&mut cover, view.width, strength.feather);
        thin(&mut cover, strength.density);
        Some(cover)
    }

    /// フォルダーや調整レイヤーに掛かるマスク。
    pub fn whole_mask(&self, layer: &Layer) -> Option<Vec<u8>> {
        let bounds = self.psd.bounds();
        join_masks(self.user_mask(layer, bounds), self.vector_mask(layer, bounds))
    }

    /// グラデーションや模様を合わせる範囲。左、上、右、下。
    fn content_frame(&self, layer: &Layer) -> [f64; 4] {
        let knots = self.psd.layer_path(layer).unwrap_or_default().subpaths;
        let anchors = knots
            .iter()
            .flat_map(|subpath| &subpath.knots)
            .map(|knot| knot.anchor);
        let frame = anchors.fold(None, |frame, (x, y)| {
            let [left, top, right, bottom] = frame.unwrap_or([x, y, x, y]);
            Some([left.min(x), top.min(y), right.max(x), bottom.max(y)])
        });
        frame.unwrap_or_else(|| {
            let area = if layer.area.is_empty() {
                self.psd.bounds()
            } else {
                layer.area
            };
            [area.left, area.top, area.right, area.bottom].map(f64::from)
        })
    }

    fn paint_content(&self, layer: &Layer, kind: FillKind, info: &Descriptor, area: Rect) -> Option<Bitmap> {
        match kind {
            SOLID => {
                let [red, green, blue] = read_color(Some(info.child("Clr ")?));
                let color = u32::from_be_bytes([255, red, green, blue]);
                Some(Bitmap::new(area.width(), area.height(), color))
            }
            GRADIENT => {
                let gradient = GradientFill::read(info, 0.0)?;
                let frame = if gradient.is_aligned {
                    self.content_frame(layer)
                } else {
                    [0.0, 0.0, self.psd.width.into(), self.psd.height.into()]
                };
                Some(gradient.draw(area, frame))
            }
            PATTERN => {
                let pattern = PatternFill::read(self.psd, info)?;
                let frame = self.content_frame(layer);
                // Photoshop では、シェイプの模様が 1 画素ずれる。
                let shift = if layer.vector_mask().is_some() { 1.0 } else { 0.0 };
                let origin = (
                    frame[0].floor() + shift + pattern.phase.0,
                    frame[1].floor() + pattern.phase.1,
                );
                Some(pattern.draw(area, origin))
            }
            _ => None,
        }
    }

    /// シェイプの線。不透明度は掛けない。
    fn paint_stroke(&self, layer: &Layer, stroke: &ShapeStroke, cover: &[u8], area: Rect) -> Option<Bitmap> {
        let (kind, info) = stroke.content.as_ref()?;
        let mut line = self.paint_content(layer, (*kind)?, info, area)?;
        apply_mask(&mut line, cover);
        Some(line)
    }

    /// 塗りの効果の上に重ねる、シェイプの線だけの画像。
    pub fn stroke_surface(&self, layer: &Layer, area: Rect) -> Option<Bitmap> {
        if layer.kind == LayerKind::Fill || layer.vector_mask()?.is_disabled() {
            return None;
        }
        let stroke = self.stroke_of(layer)?;
        let cover = self.psd.layer_path(layer)?.stroke(area.into(), &stroke.style);
        let mut line = self.paint_stroke(layer, &stroke, &bytes(&cover), area)?;
        let opacity = to_byte(stroke.opacity as f32);
        apply_mask(&mut line, &vec![opacity; cover.len()]);
        if let Some(mask) = self.user_mask(layer, area) {
            apply_mask(&mut line, &mask);
        }
        Some(line)
    }

    /// 線の付いたシェイプ。画像と、その形を返す。
    fn paint_shape(&self, layer: &Layer, area: Rect) -> Option<(Bitmap, Vec<u8>)> {
        let mask = layer.vector_mask().filter(|mask| !mask.is_disabled())?;
        let stroke = self.stroke_of(layer)?;
        let path: Path = self.psd.layer_path(layer)?;
        let mut inside = bytes(&path.fill(area.into()));
        if mask.is_inverted() {
            inside.iter_mut().for_each(|value| *value = 255 - *value);
        }
        let line = bytes(&path.stroke(area.into(), &stroke.style));
        let content = Content::of(layer).filter(|_| stroke.is_fill_enabled);
        let image = content.and_then(|content| self.paint_content(layer, content.kind, &content.info, area));
        let mut image = match image {
            Some(mut image) => {
                apply_mask(&mut image, &inside);
                image
            }
            None => Bitmap::new(area.width(), area.height(), 0),
        };
        if let Some(line) = self.paint_stroke(layer, &stroke, &line, area) {
            let mode = Mode::from_name(stroke.blend.as_bytes());
            Paint::new(mode, stroke.opacity as f32).draw(&mut image, &line, (0, 0), None);
        }
        let filled = if stroke.is_fill_enabled {
            inside
        } else {
            vec![0; line.len()]
        };
        let shape = filled
            .iter()
            .zip(line)
            .map(|(inside, line)| line.max(*inside))
            .collect();
        Some((image, shape))
    }

    fn paint_surface(&self, layer: &Layer, area: Rect) -> Option<Surface> {
        let user = self.user_mask(layer, area);
        let place = (area.left, area.top);
        let shape = Some(()).filter(|()| layer.kind != LayerKind::Fill);
        if let Some((mut image, mut shape)) = shape.and_then(|()| self.paint_shape(layer, area)) {
            if let Some(mask) = user {
                apply_mask(&mut image, &mask);
                shape = join_masks(Some(shape), Some(mask))?;
            }
            return Some(Surface {
                image,
                place,
                shape: Some(shape),
            });
        }
        let content = Content::of(layer)?;
        let mut image = self.paint_content(layer, content.kind, &content.info, area)?;
        let mask = join_masks(user, self.vector_mask(layer, area));
        if let Some(mask) = &mask {
            apply_mask(&mut image, mask);
        }
        let shape = mask.unwrap_or_else(|| vec![255; image.pixels().len()]);
        Some(Surface {
            image,
            place,
            shape: Some(shape),
        })
    }

    /// マスクを掛けた、レイヤーの画像。描くもののないレイヤーでは `None`。
    pub fn surface(&self, layer: &Layer) -> Option<Surface> {
        if layer.kind != LayerKind::Fill
            && let Ok(Some(mut image)) = self.psd.layer_image(layer, Part::Image)
            && image.pixels().iter().any(|pixel| pixel >> 24 != 0)
        {
            if let Some(mask) = self.user_mask(layer, layer.area) {
                apply_mask(&mut image, &mask);
            }
            let vector = layer.mask.as_ref().map(|mask| mask.vector).unwrap_or_default();
            // シェイプの画像には、パスの形がもう反映されている。
            let is_drawn = layer.block(b"vscg").is_some()
                && vector.density.unwrap_or(255) == 255
                && vector.feather.unwrap_or(0.0) <= 0.0
                && layer.vector_mask().is_none_or(|mask| !mask.is_inverted());
            if !is_drawn && let Some(mask) = self.vector_mask(layer, layer.area) {
                apply_mask(&mut image, &mask);
            }
            return Some(Surface {
                image,
                place: (layer.area.left, layer.area.top),
                shape: None,
            });
        }
        let bounds = self.psd.bounds();
        let area = match (layer.kind == LayerKind::Fill, layer.area.is_empty()) {
            (_, true) => bounds,
            (true, false) => bounds.union(&layer.area),
            (false, false) => layer.area,
        };
        self.paint_surface(layer, area)
    }
}
