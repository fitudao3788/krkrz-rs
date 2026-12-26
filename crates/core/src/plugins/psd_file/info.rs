//! 文書やレイヤーの性質と、描いてある画素を読む。

use krkrz_graphics::{
    Bitmap, Rect,
    psd::{ColorMode, Guides, Layer, LayerKind, LayerMask, Part, Psd, Slice},
};
use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use super::{
    PsdFile,
    convert::{BLENDS, define_area, dictionary, int, key_name, list},
    layer, psd, screen, show, text,
};
use crate::storage::layer_name;

/// レイヤーの一覧で付ける色。
const SHEET_COLORS: [&str; 12] = [
    "none", "red", "orange", "yellow", "green", "blue", "violet", "gray", "seafoam", "indigo", "magenta",
    "fuschia",
];

fn blend(layer: &Layer) -> Option<usize> {
    BLENDS.iter().position(|(_, key, _)| **key == layer.blend)
}

fn layer_type(layer: &Layer) -> i64 {
    blend(layer).map_or(13, |index| BLENDS[index].2)
}

fn layer_info(psd: &Psd, layer: &Layer) -> Value {
    let info = dictionary([
        ("width", int(layer.area.width())),
        ("height", int(layer.area.height())),
        ("opacity", int(layer.opacity)),
        ("fill_opacity", int(layer.fill_opacity)),
        ("mask", int(layer.mask.is_some())),
        ("type", int(layer_type(layer))),
        ("layer_type", int(layer.kind as i64)),
        ("blend_mode", int(blend(layer).map_or(-1, |index| index as i64))),
        (
            "blend_mode_key",
            String::from_utf8_lossy(&layer.blend).as_ref().into(),
        ),
        ("visible", int(layer.is_visible())),
        ("name", layer_name(layer).as_str().into()),
        ("clipping", int(layer.is_clipped)),
        ("layer_id", int(layer.id)),
        ("transparency_protected", int(layer.flags & 1)),
        ("obsolete", int(layer.flags >> 2 & 1)),
        // 4 番目の印が立っているときだけ、5 番目に意味がある。
        ("pixel_data_irrelevant", int(layer.flags & 0x18 == 0x18)),
        ("parent_index", int(layer.parent.map_or(-1, |index| index as i64))),
    ]);
    define_area(&info, layer.area);
    if let Some(parent) = layer.parent {
        info.define("group_layer_id", int(psd.layers[parent].id));
    }
    if !layer.states.is_empty() {
        let comps = Object::dictionary();
        for state in &layer.states {
            let value = dictionary([
                ("id", int(state.comp)),
                ("offset_x", int(state.offset.0)),
                ("offset_y", int(state.offset.1)),
                ("enable", int(state.is_visible)),
            ]);
            comps.define(&state.comp.to_string(), value.into());
        }
        info.define("layer_comp", comps.into());
    }
    if let Some(text) = &layer.text {
        info.define("text", text::info(text));
    }
    info.into()
}

fn read_layer(call: &Call, part: Part) -> Result<Value> {
    let (target, screen) = screen(call.arg(0))?;
    let psd = psd(call)?;
    let layer = layer(&psd, call.get(1)?)?;
    let is_mask = part == Part::Mask;
    if layer.kind != LayerKind::Normal && !(is_mask && layer.kind == LayerKind::Folder) {
        return Err(Error::message("invalid layer type"));
    }
    let mut image = psd
        .layer_image(layer, part)
        .map_err(|error| Error::message(error.to_string()))?;
    let mut area = layer.area;
    if is_mask {
        let outside = layer.mask.as_ref().map_or(0, |mask| mask.outside);
        area = layer.mask.as_ref().map_or(Rect::default(), |mask| mask.area);
        if image.is_none() {
            // 範囲のないマスクは、外の値だけを表す 1 画素にする。
            area = Rect::default();
            let color = 0xff00_0000 | (u32::from(outside) * 0x01_0101);
            image = Some(Bitmap::from_pixels(1, 1, vec![color]));
        }
        target.set("defaultMaskColor", int(outside))?;
    }
    // 大きさのないレイヤーは、何もしない。
    let Some(image) = image else {
        return Ok(Value::Void);
    };
    let (opacity, fill_opacity, kind) = if is_mask {
        (255, 255, 13)
    } else {
        (layer.opacity, layer.fill_opacity, layer_type(layer))
    };
    target.set("left", int(area.left))?;
    target.set("top", int(area.top))?;
    target.set("opacity", int(opacity))?;
    target.set("fill_opacity", int(fill_opacity))?;
    target.set("type", int(kind))?;
    target.set("visible", int(layer.is_visible()))?;
    target.set("name", layer_name(layer).as_str())?;
    show(&target, &screen, &image)?;
    Ok(Value::Void)
}

fn read_merged(call: &Call) -> Result<Value> {
    let (target, screen) = screen(call.arg(0))?;
    let image = call
        .native::<PsdFile>()?
        .psd
        .borrow()
        .as_ref()
        .and_then(|psd| psd.merged_image().ok());
    if let Some(image) = &image {
        show(&target, &screen, image)?;
    }
    Ok(int(image.is_some()))
}

fn slice(slice: &Slice) -> Object {
    let text = |text: &String| Value::from(text.as_str());
    let info = dictionary([
        ("id", int(slice.id)),
        ("group_id", int(slice.group)),
        ("origin", int(slice.origin)),
        ("type", int(slice.kind)),
        // 32 ビットの符号付きの値として見せる。
        ("color", int(slice.color as i32)),
        ("cell_text_is_html", int(slice.is_html)),
        ("horizontal_alignment", int(slice.alignment.0)),
        ("vertical_alignment", int(slice.alignment.1)),
        ("associated_layer_id", int(slice.layer.unwrap_or(0))),
        ("name", text(&slice.name)),
        ("url", text(&slice.url)),
        ("target", text(&slice.target)),
        ("message", text(&slice.message)),
        ("alt_tag", text(&slice.alternative)),
        ("cell_text", text(&slice.cell_text)),
    ]);
    define_area(&info, slice.area);
    info
}

fn guides(guides: &Guides) -> Object {
    let places = |places: &[i32]| list(places.iter().map(|place| int(*place)));
    dictionary([
        ("horz_grid", int(guides.grid.0)),
        ("vert_grid", int(guides.grid.1)),
        ("vertical", places(&guides.vertical)),
        ("horizontal", places(&guides.horizontal)),
    ])
}

fn comps(psd: &Psd) -> Value {
    if psd.comps.is_empty() {
        return Value::Void;
    }
    let comps = psd.comps.iter().map(|comp| {
        dictionary([
            ("id", int(comp.id)),
            ("record_visibility", int(comp.captured & 1)),
            ("record_position", int(comp.captured >> 1 & 1)),
            ("record_appearance", int(comp.captured >> 2 & 1)),
            ("name", comp.name.as_str().into()),
            ("comment", comp.comment.as_str().into()),
        ])
    });
    dictionary([("last_applied_id", int(psd.last_comp)), ("comps", list(comps))]).into()
}

fn resource(call: &Call, id: i64) -> Result<Value> {
    let psd = psd(call)?;
    let bytes = u16::try_from(id).ok().and_then(|id| psd.resource(id));
    Ok(bytes.map_or(Value::Void, |bytes| Value::Octet(bytes.into())))
}

fn layer_mask(mask: &LayerMask) -> Value {
    let flag = |bit: u8| int(mask.flags >> bit & 1);
    let info = dictionary([
        ("width", int(mask.area.width())),
        ("height", int(mask.area.height())),
        ("default_color", int(mask.outside)),
        ("flags", int(mask.flags)),
        ("relative", flag(0)),
        ("disabled", flag(1)),
        ("inverted", flag(2)),
        ("from_render", flag(3)),
        ("has_parameters", flag(4)),
    ]);
    define_area(&info, mask.area);
    for (name, strength) in [("user", mask.user), ("vector", mask.vector)] {
        if let Some(density) = strength.density {
            info.define(&format!("{name}_density"), int(density));
        }
        if let Some(feather) = strength.feather {
            info.define(&format!("{name}_feather"), feather.into());
        }
    }
    if let Some(real) = &mask.real {
        let part = dictionary([("flags", int(real.flags)), ("background", int(real.outside))]);
        define_area(&part, real.area);
        info.define("real", part.into());
    }
    info.into()
}

fn blending_ranges(layer: &Layer) -> Value {
    let pair = |(source, dest): &(i32, i32)| dictionary([("source", int(*source)), ("dest", int(*dest))]);
    match &layer.blending_ranges()[..] {
        [] => Value::Void,
        [gray, channels @ ..] => dictionary([
            ("gray", pair(gray).into()),
            ("channels", list(channels.iter().map(pair))),
        ])
        .into(),
    }
}

fn sheet_color(layer: &Layer) -> Value {
    let content = layer.block(b"lclr").and_then(|block| block.content.first_chunk());
    let Some(index) = content.map(|index| u16::from_be_bytes(*index)) else {
        return Value::Void;
    };
    let name = SHEET_COLORS.get(usize::from(index)).unwrap_or(&"unknown");
    dictionary([("index", int(index)), ("name", (*name).into())]).into()
}

fn color_table(psd: &Psd) -> Value {
    if psd.mode != ColorMode::Indexed || psd.palette.len() != 256 * 3 {
        return Value::Void;
    }
    let count = |id: u16| {
        psd.resource(id)?
            .first_chunk()
            .map(|count| i16::from_be_bytes(*count))
    };
    let transparent = count(1047).unwrap_or(-1);
    // 赤だけ、緑だけ、青だけの順に並んでいる。
    let color = |index: u8| {
        let part = |place: usize| psd.palette[place * 256 + usize::from(index)];
        let alpha = if i16::from(index) == transparent { 0 } else { 255 };
        int(u32::from_be_bytes([alpha, part(0), part(1), part(2)]))
    };
    dictionary([
        ("valid_count", int(count(1046).unwrap_or(0))),
        ("transparency_index", int(transparent)),
        ("colors", list((0..=255).map(color))),
    ])
    .into()
}

fn global_mask(psd: &Psd) -> Value {
    let content = psd.global_mask.as_ref().and_then(|mask| mask.first_chunk::<13>());
    let Some((numbers, [kind])) = content.map(|content| content.as_chunks::<2>()) else {
        return Value::Void;
    };
    let number = |place: usize| int(i16::from_be_bytes(numbers[place]));
    dictionary([
        ("overlay_color_space", number(0)),
        ("color", list((1..=4).map(number))),
        ("opacity", number(5)),
        ("kind", int(*kind)),
    ])
    .into()
}

fn thumbnail(psd: &Psd) -> Value {
    /// 画素の前にある、大きさなどの長さ。
    const HEAD: usize = 28;
    let found = [1036, 1033]
        .into_iter()
        .find_map(|id| Some((id, psd.resource(id)?)));
    let Some((id, (head, data))) =
        found.and_then(|(id, content)| Some((id, content.split_at_checked(HEAD)?)))
    else {
        return Value::Void;
    };
    let (numbers, _) = head.as_chunks::<4>();
    let number = |place: usize| u32::from_be_bytes(numbers[place]);
    let format = if number(0) == 1 { "jpeg" } else { "raw" };
    dictionary([
        ("format", format.into()),
        ("width", int(number(1))),
        ("height", int(number(2))),
        ("bits", int(number(6) >> 16)),
        ("resource_id", int(id)),
        ("data", Value::Octet(data.into())),
    ])
    .into()
}

pub fn register(class: ClassBuilder) -> ClassBuilder {
    class
        .method("getLayerType", |call| {
            Ok(int(layer(&*psd(call)?, call.get(0)?)?.kind as i64))
        })
        .method("getLayerName", |call| {
            Ok(layer_name(layer(&*psd(call)?, call.get(0)?)?).as_str().into())
        })
        .method("getLayerInfo", |call| {
            let psd = psd(call)?;
            Ok(layer_info(&psd, layer(&psd, call.get(0)?)?))
        })
        .method("getLayerData", |call| read_layer(call, Part::Masked))
        .method("getLayerDataRaw", |call| read_layer(call, Part::Image))
        .method("getLayerDataMask", |call| read_layer(call, Part::Mask))
        .method("getBlend", read_merged)
        .method("getSlices", |call| {
            let psd = psd(call)?;
            let Some(slices) = &psd.slices else {
                return Ok(Value::Void);
            };
            let info = dictionary([
                ("name", slices.name.as_str().into()),
                ("slices", list(slices.slices.iter().map(slice))),
            ]);
            define_area(&info, slices.area);
            Ok(info.into())
        })
        .method("getGuides", |call| {
            Ok(psd(call)?
                .guides
                .as_ref()
                .map_or(Value::Void, |found| guides(found).into()))
        })
        .method("getImageResourceIds", |call| {
            Ok(list(psd(call)?.resource_ids().map(|id| int(i64::from(id)))))
        })
        .method("getImageResource", |call| resource(call, call.get(0)?))
        .method("getICCProfile", |call| resource(call, 1039))
        .method("getEXIF", |call| resource(call, 1058))
        .method("getXMP", |call| {
            let psd = psd(call)?;
            let text = psd.resource(1060).map(String::from_utf8_lossy);
            Ok(text.map_or(Value::Void, |text| text.as_ref().into()))
        })
        .method("getLayerComp", |call| Ok(comps(&*psd(call)?)))
        .method("getLayerMask", |call| {
            let psd = psd(call)?;
            let mask = &layer(&psd, call.get(0)?)?.mask;
            Ok(mask.as_ref().map_or(Value::Void, layer_mask))
        })
        .method("getLayerBlendingRanges", |call| {
            Ok(blending_ranges(layer(&*psd(call)?, call.get(0)?)?))
        })
        .method("getLayerSheetColor", |call| {
            Ok(sheet_color(layer(&*psd(call)?, call.get(0)?)?))
        })
        .method("getLayerInfoKeys", |call| {
            let psd = psd(call)?;
            let blocks = layer(&psd, call.get(0)?)?.blocks.iter();
            Ok(list(blocks.map(|block| key_name(&block.key))))
        })
        .method("getColorTable", |call| Ok(color_table(&*psd(call)?)))
        .method("getGlobalLayerMask", |call| Ok(global_mask(&*psd(call)?)))
        .method("getThumbnail", |call| Ok(thumbnail(&*psd(call)?)))
}
