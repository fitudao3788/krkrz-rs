//! レイヤーの並びと性質と画素の書き換え、ファイルへの書き出し。

use std::rc::Rc;

use krkrz_graphics::{
    Bitmap,
    psd::{ColorMode, Layer, LayerMask, Psd},
};
use krkrz_tjs2::{Call, ClassBuilder, Error, Result, Value};

use super::{
    PsdFile,
    convert::{BLENDS, dictionary, int, key, number_or_none},
    psd, screen,
};
use crate::engine::engine;

/// 範囲の外の番号は、どのレイヤーでもないものにする。
fn index(call: &Call, place: usize) -> Result<usize> {
    Ok(usize::try_from(call.get::<i64>(place)?).unwrap_or(usize::MAX))
}

/// 負の番号か、省略したときは、いちばん上を表す。
fn insertion(call: &Call, place: usize) -> Result<Option<usize>> {
    Ok(usize::try_from(call.get_or::<i64>(place, -1)?).ok())
}

fn byte(call: &Call, place: usize) -> Result<u8> {
    Ok(call.get::<i64>(place)?.clamp(0, 255) as u8)
}

fn change<T>(call: &Call, change: impl FnOnce(&mut Psd) -> T) -> Result<Option<T>> {
    Ok(call.native::<PsdFile>()?.change(change))
}

/// 書き換えられたかどうかを返す。
fn succeeds(call: &Call, action: impl FnOnce(&mut Psd) -> bool) -> Result<Value> {
    Ok(int(change(call, action)?.unwrap_or(false)))
}

/// 新しい番号か、できなければ `-1` を返す。
fn places(call: &Call, action: impl FnOnce(&mut Psd) -> Option<usize>) -> Result<Value> {
    Ok(number_or_none(change(call, action)?.flatten()))
}

/// 先頭の引数の番号のレイヤーを書き換える。
fn edit_layer(call: &Call, action: impl FnOnce(&mut Layer)) -> Result<Value> {
    let index = index(call, 0)?;
    succeeds(call, |psd| psd.edit(index).map(action).is_some())
}

fn edit_mask(call: &Call, action: impl FnOnce(&mut LayerMask)) -> Result<Value> {
    let index = index(call, 0)?;
    succeeds(call, |psd| {
        let layer = psd.edit(index).filter(|layer| layer.mask.is_some());
        layer.map(|layer| layer.edit_mask(action)).is_some()
    })
}

fn image(call: &Call, place: usize) -> Result<Option<Bitmap>> {
    Ok(screen(call.arg(place))?.1.image())
}

/// 番号か、ファイルに書かれている 4 文字の名前。
fn blend(value: &Value) -> Result<[u8; 4]> {
    if let Value::String(name) = value {
        return key(&name.to_string()).ok_or_else(|| Error::message("blend mode must have 4 letters"));
    }
    let number = value.int()?;
    let found = usize::try_from(number).ok().and_then(|number| BLENDS.get(number));
    Ok(found.map_or(*b"norm", |(_, key, _)| **key))
}

fn save(call: &Call) -> Result<Value> {
    let psd = psd(call)?;
    let name: String = call.get(0)?;
    let result = engine().storage.borrow_mut().write(&name, &psd.to_bytes());
    Ok(int(result.is_ok()))
}

fn create_blank(call: &Call) -> Result<Value> {
    let (width, height) = (call.get(0)?, call.get(1)?);
    let is_rgb = call.get_or(2, ColorMode::Rgb as i64)? == ColorMode::Rgb as i64;
    let file: Rc<PsdFile> = call.native()?;
    let psd = Psd::blank(width, height).filter(|_| is_rgb);
    Ok(int(psd.is_some() && file.replace(psd, None)))
}

fn add_layer(call: &Call) -> Result<Value> {
    let name: String = call.get(0)?;
    let place = (call.get(1)?, call.get(2)?);
    let Some(image) = image(call, 3)? else {
        return Ok(number_or_none(None));
    };
    let blend = blend(call.given(4).unwrap_or(&int(0)))?;
    let opacity = call.get_or::<i64>(5, 255)?.clamp(0, 255) as u8;
    let above = insertion(call, 6)?;
    places(call, |psd| {
        psd.add_layer(&name, place, &image, blend, opacity, above)
    })
}

pub fn register(class: ClassBuilder) -> ClassBuilder {
    class
        .method("save", save)
        .method("createBlank", create_blank)
        .method("deleteLayer", |call| {
            let index = index(call, 0)?;
            succeeds(call, |psd| psd.delete(index))
        })
        .method("moveLayer", |call| {
            let (from, to) = (index(call, 0)?, index(call, 1)?);
            succeeds(call, |psd| psd.move_layer(from, to))
        })
        .method("groupSpan", |call| {
            let index = index(call, 0)?;
            let file: Rc<PsdFile> = call.native()?;
            let group = file.psd.borrow().as_ref().and_then(|psd| psd.group(index));
            Ok(group.map_or(Value::Void, |group| {
                let (start, count) = (group.start as i64, group.len() as i64);
                dictionary([("start", int(start)), ("count", int(count))]).into()
            }))
        })
        .method("moveLayerSibling", |call| {
            let (index, is_up) = (index(call, 0)?, call.get_or(1, true)?);
            places(call, |psd| psd.move_beside(index, is_up))
        })
        .method("moveLayerRange", |call| {
            let (from, count, to) = (index(call, 0)?, index(call, 1)?, index(call, 2)?);
            succeeds(call, |psd| psd.move_range(from..from.saturating_add(count), to))
        })
        .method("duplicateLayer", |call| {
            let index = index(call, 0)?;
            places(call, |psd| psd.duplicate(index))
        })
        .method("copyLayerFrom", |call| {
            let source = call
                .arg(0)
                .as_object()
                .and_then(|object| object.native::<PsdFile>());
            let source = source.ok_or_else(|| Error::message("not a PSD instance"))?;
            let (index, place) = (index(call, 1)?, insertion(call, 2)?);
            let Some(source) = source.psd.borrow().clone() else {
                return Ok(number_or_none(None));
            };
            places(call, |psd| psd.copy_layer(&source, index, place))
        })
        .method("addLayer", add_layer)
        .method("setLayerName", |call| {
            let name: String = call.get(1)?;
            edit_layer(call, |layer| layer.rename(&name))
        })
        .method("setFillOpacity", |call| {
            let opacity = byte(call, 1)?;
            edit_layer(call, |layer| layer.set_fill_opacity(opacity))
        })
        .method("setLayerOpacity", |call| {
            let opacity = byte(call, 1)?;
            edit_layer(call, |layer| layer.opacity = opacity)
        })
        .method("setLayerClipping", |call| {
            let is_clipped = call.get(1)?;
            edit_layer(call, |layer| layer.is_clipped = is_clipped)
        })
        .method("setLayerVisible", |call| {
            let is_visible = call.get(1)?;
            edit_layer(call, |layer| layer.set_visible(is_visible))
        })
        .method("setLayerBlendMode", |call| {
            let blend = blend(call.arg(1))?;
            edit_layer(call, |layer| layer.set_blend(blend))
        })
        .method("setMaskDisabled", |call| {
            let is_disabled: bool = call.get(1)?;
            edit_mask(call, |mask| {
                mask.flags =
                    mask.flags & !LayerMask::DISABLED | (u8::from(is_disabled) * LayerMask::DISABLED);
            })
        })
        .method("setMaskDensity", |call| {
            let density = byte(call, 1)?;
            edit_mask(call, |mask| mask.user.density = Some(density))
        })
        .method("setMaskFeather", |call| {
            let feather = call.get(1)?;
            edit_mask(call, |mask| mask.user.feather = Some(feather))
        })
        .method("setMaskDefaultColor", |call| {
            let outside = byte(call, 1)?;
            edit_mask(call, |mask| mask.outside = outside)
        })
        .method("setLayerPixels", |call| {
            let (index, image) = (index(call, 0)?, image(call, 1)?);
            succeeds(call, |psd| {
                image.is_some_and(|image| psd.set_pixels(index, &image))
            })
        })
        .method("setLayerMaskPixels", |call| {
            let (index, image) = (index(call, 0)?, image(call, 1)?);
            let (top, left) = (call.get(2)?, call.get(3)?);
            succeeds(call, |psd| {
                image.is_some_and(|image| psd.set_mask_pixels(index, &image, (left, top)))
            })
        })
        .method("setMergedImage", |call| {
            let image = image(call, 0)?;
            succeeds(call, |psd| {
                image.is_some_and(|image| psd.set_merged_image(&image))
            })
        })
}
