//! パスとシェイプの情報と、その塗りや線の画像。

use krkrz_graphics::{
    Bitmap,
    psd::{
        Psd,
        path::{Alignment, Cap, Join, Knot, Path, StrokeStyle, Subpath, TOLERANCE, View},
        shape::{Origin, Shape, ShapePart, ShapeStroke},
    },
};
use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use super::{
    convert::{dictionary, elements, int, key_name, list, member, reals},
    describe::{fill_name, to_dictionary},
    draw::{in_threads, show_at},
    layer, psd, screen,
};

/// 作業中のパスの番号。
const WORK_PATH: u16 = 1025;

const ALIGNMENTS: [(&str, Alignment); 3] = [
    ("outside", Alignment::Outside),
    ("inside", Alignment::Inside),
    ("center", Alignment::Center),
];
const CAPS: [(&str, Cap); 3] = [
    ("butt", Cap::Butt),
    ("round", Cap::Round),
    ("square", Cap::Square),
];
const JOINS: [(&str, Join); 3] = [
    ("miter", Join::Miter),
    ("round", Join::Round),
    ("bevel", Join::Bevel),
];
const PARTS: [(&str, ShapePart); 3] = [
    ("fill", ShapePart::Fill),
    ("stroke", ShapePart::Stroke),
    ("both", ShapePart::Both),
];

fn name_of<T: PartialEq>(names: &[(&'static str, T)], value: &T) -> Value {
    let found = names.iter().find(|(_, other)| other == value);
    found.map_or(Value::Void, |(name, _)| (*name).into())
}

fn position((x, y): (f64, f64)) -> Value {
    list([x, y].into_iter())
}

fn path_info(path: &Path) -> Value {
    let knot = |knot: &Knot| {
        dictionary([
            ("anchor", position(knot.anchor)),
            ("preceding", position(knot.preceding)),
            ("leaving", position(knot.leaving)),
            ("linked", int(knot.is_linked)),
        ])
    };
    let subpath = |subpath: &Subpath| {
        dictionary([
            ("closed", int(subpath.is_closed)),
            ("operation", int(subpath.operation)),
            ("index", int(subpath.index)),
            ("knots", list(subpath.knots.iter().map(knot))),
        ])
    };
    let info = dictionary([("subpaths", list(path.subpaths.iter().map(subpath)))]);
    if let Some(fill) = path.initial_fill {
        info.define("initial_fill", int(fill));
    }
    if let Some([top, left, bottom, right, resolution]) = path.clipboard {
        let clipboard = [
            ("top", top),
            ("left", left),
            ("bottom", bottom),
            ("right", right),
            ("resolution", resolution),
        ];
        let clipboard = dictionary(clipboard.map(|(name, value)| (name, value.into())));
        info.define("clipboard", clipboard.into());
    }
    info.into()
}

fn vector_mask(psd: &Psd, index: i64) -> Result<Value> {
    let layer = layer(psd, index)?;
    let (Some(mask), Some(path)) = (layer.vector_mask(), psd.layer_path(layer)) else {
        return Ok(Value::Void);
    };
    Ok(dictionary([
        ("key", key_name(&mask.key)),
        ("inverted", int(mask.is_inverted())),
        ("not_linked", int(mask.is_unlinked())),
        ("disabled", int(mask.is_disabled())),
        ("path", path_info(&path)),
    ])
    .into())
}

fn saved_paths(psd: &Psd) -> Value {
    let (width, height) = (psd.width.into(), psd.height.into());
    list(psd.paths().iter().map(|saved| {
        let kind = if saved.id == WORK_PATH { "work" } else { "saved" };
        let info = dictionary([
            ("id", int(saved.id)),
            ("kind", kind.into()),
            ("name", Value::Octet(saved.raw_name[..].into())),
            ("path", path_info(&saved.path.scaled(width, height))),
        ]);
        if let Some(name) = &saved.name {
            info.define("unicode_name", name.as_str().into());
        }
        info
    }))
}

fn stroke_info(stroke: &ShapeStroke) -> Value {
    let style = &stroke.style;
    let info = dictionary([
        ("width", style.width.into()),
        ("alignment", name_of(&ALIGNMENTS, &style.alignment)),
        ("cap", name_of(&CAPS, &style.cap)),
        ("join", name_of(&JOINS, &style.join)),
        ("miter_limit", style.miter_limit.into()),
        ("dashes", list(style.dashes.iter().copied())),
        ("dash_offset", style.dash_offset.into()),
        ("opacity", stroke.opacity.into()),
        ("blend_mode", stroke.blend.as_str().into()),
    ]);
    if let Some((kind, content)) = &stroke.content {
        if let Some(name) = kind.as_ref().and_then(fill_name) {
            info.define("content_kind", name.into());
        }
        info.define("content", to_dictionary(content));
    }
    info.into()
}

fn origin_info(origin: &Origin) -> Object {
    let info = dictionary([
        ("type_id", int(origin.kind)),
        ("index", int(origin.index)),
        ("invalidated", int(origin.is_invalidated)),
    ]);
    let name = match origin.kind {
        1 => Some("rectangle"),
        2 => Some("rounded_rectangle"),
        4 => Some("line"),
        5 => Some("ellipse"),
        _ => None,
    };
    if let Some(name) = name {
        info.define("type", name.into());
    }
    for (name, values) in [("box", origin.area), ("radii", origin.radii)] {
        if let Some(values) = values {
            info.define(name, list(values.into_iter()));
        }
    }
    if let Some((line, weight)) = origin.line {
        info.define("line", list(line.into_iter()));
        info.define("line_weight", weight.into());
    }
    info
}

fn shape_info(shape: &Shape) -> Object {
    let stroke = shape.stroke.as_ref();
    let info = dictionary([
        (
            "fill_enabled",
            int(stroke.is_none_or(|stroke| stroke.is_fill_enabled)),
        ),
        (
            "stroke_enabled",
            int(stroke.is_some_and(|stroke| stroke.is_enabled)),
        ),
        ("origins", list(shape.origins.iter().map(origin_info))),
    ]);
    if let Some((kind, content)) = &shape.fill {
        let fill = dictionary([("descriptor", to_dictionary(content))]);
        if let Some(name) = fill_name(kind) {
            fill.define("kind", name.into());
        }
        info.define("fill", fill.into());
    }
    if let Some(stroke) = stroke {
        info.define("stroke", stroke_info(stroke));
    }
    info
}

fn read_point(value: &Value) -> Result<(f64, f64)> {
    match reals(value)?[..] {
        [x, y, ..] => Ok((x, y)),
        _ => Err(Error::message("point must be [x, y]")),
    }
}

/// 辞書の代わりに、座標だけを書いてもよい。
fn read_knot(value: &Value) -> Result<Knot> {
    let anchor = match elements(value) {
        Some(_) => read_point(value)?,
        None => read_point(&member(value, "anchor")?.unwrap_or_default())?,
    };
    let control = |name: &str| match elements(value) {
        Some(_) => Ok(anchor),
        None => member(value, name)?.map_or(Ok(anchor), |point| read_point(&point)),
    };
    Ok(Knot {
        preceding: control("preceding")?,
        anchor,
        leaving: control("leaving")?,
        is_linked: false,
    })
}

fn read_path(value: &Value) -> Result<Path> {
    if value.as_object().is_none() {
        return Err(Error::message("path must be a dictionary or an array"));
    }
    let mut path = Path::default();
    let subpaths = match elements(value) {
        Some(subpaths) => subpaths,
        None => {
            let subpaths = member(value, "subpaths")?.ok_or_else(|| Error::message("path needs subpaths"))?;
            let fill = member(value, "initial_fill")?
                .map(|fill| fill.int())
                .transpose()?;
            path.initial_fill = fill.map(|fill| fill as i32);
            elements(&subpaths).unwrap_or_default()
        }
    };
    for value in &subpaths {
        let knots = member(value, "knots")?.and_then(|knots| elements(&knots));
        path.subpaths.push(Subpath {
            is_closed: member(value, "closed")?.map_or(Ok(1), |value| value.int())? != 0,
            operation: member(value, "operation")?.map_or(Ok(-1), |value| value.int())? as i32,
            index: 0,
            knots: knots
                .unwrap_or_default()
                .iter()
                .map(read_knot)
                .collect::<Result<_>>()?,
        });
    }
    Ok(path)
}

fn pick<T: Copy>(style: &Value, key: &str, names: &[(&str, T)], default: T) -> Result<T> {
    let Some(value) = member(style, key)? else {
        return Ok(default);
    };
    let name = value.string()?.to_string();
    let found = names.iter().find(|(other, _)| *other == name);
    found
        .map(|(_, value)| *value)
        .ok_or_else(|| Error::message(format!("unknown {key}: {name}")))
}

fn real(style: &Value, name: &str, default: f64) -> Result<f64> {
    member(style, name)?.map_or(Ok(default), |value| value.real())
}

fn read_style(style: &Value) -> Result<StrokeStyle> {
    let miter_limit = real(style, "miter_limit", 4.0)?;
    Ok(StrokeStyle {
        width: real(style, "line_width", 1.0)?,
        alignment: pick(style, "alignment", &ALIGNMENTS, Alignment::Center)?,
        cap: pick(style, "cap", &CAPS, Cap::Butt)?,
        join: pick(style, "join", &JOINS, Join::Miter)?,
        miter_limit: if miter_limit > 0.0 { miter_limit } else { 4.0 },
        dashes: member(style, "dashes")?.map_or(Ok(Vec::new()), |dashes| reals(&dashes))?,
        dash_offset: real(style, "dash_offset", 0.0)?,
    })
}

/// 描く大きさを、引数の `index` 番目と次から読む。
fn read_view(call: &Call, index: usize, (left, top): (f64, f64)) -> Result<View> {
    /// 画素の数の上限。
    const MOST: i64 = 1 << 28;
    let (width, height): (i64, i64) = (call.get(index)?, call.get(index + 1)?);
    if width <= 0 || height <= 0 {
        return Err(Error::message("width and height must be positive"));
    }
    if width.checked_mul(height).is_none_or(|count| count > MOST) {
        return Err(Error::message("raster too large"));
    }
    Ok(View {
        left,
        top,
        width: width as usize,
        height: height as usize,
    })
}

/// 覆う割合を、不透明な灰色の濃さで表した画像。
fn gray(width: usize, height: usize, values: impl Iterator<Item = u8>) -> Bitmap {
    let pixels = values
        .map(|value| 0xff00_0000 | (u32::from(value) * 0x01_0101))
        .collect();
    Bitmap::from_pixels(width as i32, height as i32, pixels)
}

fn show_coverage(target: &Value, view: View, covered: &[f32]) -> Result<Value> {
    let values = covered
        .iter()
        .map(|value| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    show_at(target, &gray(view.width, view.height, values), (0, 0))?;
    Ok(Value::Void)
}

fn shape_mask(call: &Call) -> Result<Value> {
    screen(call.arg(0))?;
    let psd = psd(call)?;
    let layer = layer(&psd, call.get(1)?)?;
    let part: String = call.get_or(2, String::new())?;
    let part = match PARTS.iter().find(|(name, _)| *name == part) {
        Some((_, part)) => *part,
        None if part.is_empty() => ShapePart::Both,
        None => return Err(Error::message("part must be fill, stroke or both")),
    };
    let Some((area, values)) = in_threads(|| psd.shape_mask(layer, part)) else {
        return Ok(Value::Void);
    };
    let (width, height) = (area.width(), area.height());
    let image = gray(width as usize, height as usize, values.into_iter());
    show_at(call.arg(0), &image, (area.left, area.top))?;
    Ok(dictionary([
        ("left", int(area.left)),
        ("top", int(area.top)),
        ("width", int(width)),
        ("height", int(height)),
    ])
    .into())
}

fn flatten(call: &Call) -> Result<Value> {
    let path = read_path(call.arg(0))?;
    let tolerance = call.get_or(1, TOLERANCE)?;
    Ok(list(path.subpaths.iter().map(|subpath| {
        let points = subpath.flatten(tolerance).points();
        dictionary([
            ("closed", int(subpath.is_closed)),
            ("operation", int(subpath.operation)),
            ("points", list(points.into_iter().map(position))),
        ])
    })))
}

pub fn register(class: ClassBuilder) -> ClassBuilder {
    class
        .method("getVectorMask", |call| vector_mask(&*psd(call)?, call.get(0)?))
        .method("getPaths", |call| Ok(saved_paths(&*psd(call)?)))
        .method("getLayerShape", |call| {
            let psd = psd(call)?;
            let layer = layer(&psd, call.get(0)?)?;
            let Some(shape) = psd.shape(layer) else {
                return Ok(Value::Void);
            };
            let info = shape_info(&shape);
            if let Some(path) = psd.layer_path(layer) {
                info.define("path", path_info(&path));
            }
            Ok(info.into())
        })
        .method("getShapeMask", shape_mask)
        .static_method("flattenPath", flatten)
        .static_method("rasterizePath", |call| {
            screen(call.arg(0))?;
            let view = read_view(call, 2, (call.get_or(4, 0.0)?, call.get_or(5, 0.0)?))?;
            let path = read_path(call.arg(1))?;
            show_coverage(call.arg(0), view, &in_threads(|| path.fill(view)))
        })
        .static_method("strokePath", |call| {
            screen(call.arg(0))?;
            let style = call.arg(4);
            let view = read_view(call, 2, (real(style, "left", 0.0)?, real(style, "top", 0.0)?))?;
            let (path, style) = (read_path(call.arg(1))?, read_style(style)?);
            show_coverage(call.arg(0), view, &in_threads(|| path.stroke(view, &style)))
        })
}
