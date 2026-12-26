//! シェイプの塗りと線。

use super::{
    Descriptor, Item, Psd,
    composite::blend::to_byte,
    layer::Layer,
    path::{Alignment, Cap, Join, Path, StrokeStyle, View},
};
use crate::Rect;

/// 塗りの中身の種類。付加情報の名前で表す。
pub type FillKind = [u8; 4];
pub const SOLID: FillKind = *b"SoCo";
pub const GRADIENT: FillKind = *b"GdFl";
pub const PATTERN: FillKind = *b"PtFl";

#[derive(Clone, Debug)]
pub struct ShapeStroke {
    pub is_enabled: bool,
    pub is_fill_enabled: bool,
    pub style: StrokeStyle,
    /// 0 から 1。
    pub opacity: f64,
    pub blend: String,
    pub content: Option<(Option<FillKind>, Descriptor)>,
}

/// 長方形や楕円として編集できる形。
#[derive(Clone, Debug)]
pub struct Origin {
    pub kind: i64,
    pub index: i64,
    /// 左、上、右、下。
    pub area: Option<[f64; 4]>,
    /// 左上から時計回りの、角の丸み。
    pub radii: Option<[f64; 4]>,
    pub line: Option<([f64; 4], f64)>,
    pub is_invalidated: bool,
}

#[derive(Clone, Debug)]
pub struct Shape {
    pub fill: Option<(FillKind, Descriptor)>,
    pub stroke: Option<ShapeStroke>,
    pub origins: Vec<Origin>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapePart {
    Fill,
    Stroke,
    Both,
}

fn numbers(info: &Descriptor, names: [&str; 4]) -> [f64; 4] {
    names.map(|name| info.number(name).unwrap_or(0.0))
}

fn content_kind(content: &Descriptor) -> Option<FillKind> {
    [("Grad", GRADIENT), ("Ptrn", PATTERN), ("Clr ", SOLID)]
        .into_iter()
        .find_map(|(name, kind)| content.get(name).map(|_| kind))
}

impl ShapeStroke {
    /// `dpi` は、ポイントで書かれた幅を画素に直すのに使う。
    fn new(info: &Descriptor, dpi: f64) -> Self {
        let width = match info.get("strokeStyleLineWidth") {
            Some(Item::Measure([b'#', b'P', b'n', b't'], width)) => width * dpi / 72.0,
            item => item.and_then(Item::number).unwrap_or(1.0),
        };
        let dashes = info.list("strokeStyleLineDashSet").iter();
        let content = info.child("strokeStyleContent");
        Self {
            is_enabled: info.flag("strokeEnabled").unwrap_or(true),
            is_fill_enabled: info.flag("fillEnabled").unwrap_or(true),
            style: StrokeStyle {
                width,
                alignment: match info.choice("strokeStyleLineAlignment") {
                    b"strokeStyleAlignOutside" => Alignment::Outside,
                    b"strokeStyleAlignInside" => Alignment::Inside,
                    _ => Alignment::Center,
                },
                cap: match info.choice("strokeStyleLineCapType") {
                    b"strokeStyleRoundCap" => Cap::Round,
                    b"strokeStyleSquareCap" => Cap::Square,
                    _ => Cap::Butt,
                },
                join: match info.choice("strokeStyleLineJoinType") {
                    b"strokeStyleRoundJoin" => Join::Round,
                    b"strokeStyleBevelJoin" => Join::Bevel,
                    _ => Join::Miter,
                },
                miter_limit: info.number("strokeStyleMiterLimit").unwrap_or(100.0),
                // 破線の長さは、線の幅に対する比で書かれている。
                dashes: dashes.filter_map(Item::number).map(|dash| dash * width).collect(),
                dash_offset: info.number("strokeStyleLineDashOffset").unwrap_or(0.0) * width,
            },
            opacity: info.number("strokeStyleOpacity").unwrap_or(100.0) / 100.0,
            blend: String::from_utf8_lossy(info.choice("strokeStyleBlendMode")).into(),
            content: content.map(|content| (content_kind(content), content.clone())),
        }
    }
}

impl Origin {
    fn new(info: &Descriptor) -> Self {
        let line = info
            .child("keyOriginLineStart")
            .zip(info.child("keyOriginLineEnd"));
        Self {
            kind: info.integer("keyOriginType").unwrap_or(0),
            index: info.integer("keyOriginIndex").unwrap_or(0),
            area: info
                .child("keyOriginShapeBBox")
                .map(|area| numbers(area, ["Left", "Top ", "Rght", "Btom"])),
            radii: info
                .child("keyOriginRRectRadii")
                .map(|radii| numbers(radii, ["topLeft", "topRight", "bottomRight", "bottomLeft"])),
            line: line.map(|(start, end)| {
                let at = |point: &Descriptor, name: &str| point.number(name).unwrap_or(0.0);
                let ends = [
                    at(start, "Hrzn"),
                    at(start, "Vrtc"),
                    at(end, "Hrzn"),
                    at(end, "Vrtc"),
                ];
                (ends, info.number("keyOriginLineWeight").unwrap_or(1.0))
            }),
            is_invalidated: info.flag("keyShapeInvalidated").unwrap_or(false),
        }
    }
}

impl Psd {
    /// シェイプでなければ `None`。
    pub fn shape(&self, layer: &Layer) -> Option<Shape> {
        let fill = layer.descriptor(b"vscg", 8).and_then(|info| {
            let kind = layer.block(b"vscg")?.content.first_chunk()?;
            Some((*kind, info))
        });
        let stroke = layer.descriptor(b"vstk", 4);
        let origins = layer.descriptor(b"vogk", 8);
        if fill.is_none() && stroke.is_none() && origins.is_none() {
            return None;
        }
        let origins = origins.iter().flat_map(|info| info.list("keyDescriptorList"));
        Some(Shape {
            fill,
            stroke: stroke.map(|info| ShapeStroke::new(&info, self.resolution.0)),
            origins: origins.filter_map(Item::descriptor).map(Origin::new).collect(),
        })
    }

    /// 文書の画素を単位にした、レイヤーのパス。
    pub fn layer_path(&self, layer: &Layer) -> Option<Path> {
        let mask = layer.vector_mask()?;
        Some(mask.path.scaled(self.width.into(), self.height.into()))
    }

    /// シェイプやベクターマスクが覆う割合と、その範囲。
    pub fn shape_mask(&self, layer: &Layer, part: ShapePart) -> Option<(Rect, Vec<u8>)> {
        /// 画素の数の上限。
        const MOST: i64 = 1 << 28;
        let mask = layer.vector_mask()?;
        let path = self.layer_path(layer)?;
        let has_fill = part != ShapePart::Stroke;
        let stroke = self
            .shape(layer)
            .and_then(|shape| shape.stroke)
            .filter(|stroke| part != ShapePart::Fill && stroke.is_enabled && stroke.style.width > 0.0);
        if !has_fill && stroke.is_none() {
            return None;
        }
        // 線がはみ出す分も含める。
        let reach = 1.0 + stroke.as_ref().map_or(0.0, |stroke| stroke.style.reach());
        let bounds = path.bounds().map(|[left, top, right, bottom]| Rect {
            left: (left - reach).floor() as i32,
            top: (top - reach).floor() as i32,
            right: (right + reach).ceil() as i32,
            bottom: (bottom + reach).ceil() as i32,
        });
        let is_whole = has_fill && (mask.is_inverted() || path.initial_fill == Some(1));
        let area = match (bounds, is_whole) {
            (Some(area), true) => area.union(&self.bounds()),
            (None, true) => self.bounds(),
            (area, false) => area?,
        };
        let size = i64::from(area.right) - i64::from(area.left);
        let size = size.saturating_mul(i64::from(area.bottom) - i64::from(area.top));
        if !(1..=MOST).contains(&size) {
            return None;
        }
        let view = View::from(area);
        let mut covered = if has_fill {
            path.fill(view)
        } else {
            vec![0.0; size as usize]
        };
        if has_fill && mask.is_inverted() {
            covered.iter_mut().for_each(|value| *value = 1.0 - *value);
        }
        if let Some(stroke) = stroke {
            for (value, line) in covered.iter_mut().zip(path.stroke(view, &stroke.style)) {
                *value = line.max(*value);
            }
        }
        Some((area, covered.into_iter().map(to_byte).collect()))
    }
}

impl From<Rect> for View {
    fn from(area: Rect) -> Self {
        Self {
            left: area.left.into(),
            top: area.top.into(),
            width: area.width() as usize,
            height: area.height() as usize,
        }
    }
}
