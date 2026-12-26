//! `Layer` に画像の加工を足すプラグイン。

use std::rc::Rc;

use krkrz_graphics::{Bitmap, Rect, effects::OutsideAlpha, load::encode_png};
use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use crate::{
    engine::engine,
    native::layer::{Layer, LayerType, source},
};

fn this(call: &Call) -> Result<Rc<Layer>> {
    call.native()
}

fn image(layer: &Layer) -> Result<Bitmap> {
    layer
        .image()
        .ok_or_else(|| Error::message("画像のないレイヤーです"))
}

/// 切り抜きの範囲に効果をかける。
fn apply(call: &Call, effect: impl FnOnce(&mut Bitmap, Rect)) -> Result<Value> {
    this(call)?.edit_image(|image, clip| {
        effect(image, clip);
        clip
    })?;
    Ok(Value::Void)
}

/// 切り抜きによらず、画像全体を変える。
fn apply_all(call: &Call, effect: impl FnOnce(&mut Bitmap)) -> Result<Value> {
    this(call)?.edit_image(|image, _| {
        effect(image);
        image.bounds()
    })?;
    Ok(Value::Void)
}

fn next_random() -> f32 {
    krkrz_tjs2::random() as f32
}

fn area_value(area: Option<Rect>) -> Value {
    let Some(area) = area else { return Value::Void };
    let result = Object::dictionary();
    for (name, value) in [
        ("x", area.left),
        ("y", area.top),
        ("w", area.width()),
        ("h", area.height()),
    ] {
        result.define(name, value.into());
    }
    result.into()
}

pub fn register_image(global: &Object) {
    ClassBuilder::extend(global, "Layer")
        .method("light", |call| {
            let (brightness, contrast) = (call.get(0)?, call.get(1)?);
            apply(call, |image, area| image.light(area, brightness, contrast))
        })
        .method("colorize", |call| {
            let (hue, saturation, blend) = (call.get(0)?, call.get(1)?, call.get(2)?);
            apply(call, |image, area| image.colorize(area, hue, saturation, blend))
        })
        .method("modulate", |call| {
            let (hue, saturation, luminance) = (call.get(0)?, call.get(1)?, call.get(2)?);
            apply(call, |image, area| {
                image.modulate(area, hue, saturation, luminance)
            })
        })
        .method("noise", |call| {
            let level = call.get(0)?;
            apply(call, |image, area| image.noise(area, level, next_random))
        })
        .method("generateWhiteNoise", |call| {
            apply(call, |image, area| image.white_noise(area, next_random))
        });
}

pub fn register_raster(global: &Object) {
    ClassBuilder::extend(global, "Layer").method("copyRaster", |call| {
        call.require(5)?;
        let source = source(call.arg(0))?.image;
        let (amplitude, lines, cycle, time) = (call.get(1)?, call.get(2)?, call.get(3)?, call.get(4)?);
        apply(call, |image, area| {
            image.copy_raster(area, &source, amplitude, lines, cycle, time)
        })
    });
}

fn clip_alpha_rect(call: &Call) -> Result<Value> {
    call.require(7)?;
    let place = (call.get(0)?, call.get(1)?);
    let mask = source(call.arg(2))?.image;
    let area = Rect::new(call.get(3)?, call.get(4)?, call.get(5)?, call.get(6)?);
    let outside = OutsideAlpha(call.get_or::<i32>(7, -1)?.try_into().ok());
    let is_premultiplied = this(call)?.kind() == LayerType::ADD_ALPHA;
    apply(call, |image, clip| {
        image.clip_alpha(clip, place, &mask, area, outside, is_premultiplied)
    })
}

fn copy_alpha_to_province(call: &Call) -> Result<Value> {
    let threshold = call.get_or(0, -1)?;
    let (matched, otherwise) = (call.get_or(1, 1)?, call.get_or(2, 0)?);
    let this = this(call)?;
    let image = image(&this)?;
    this.edit_province(|province, clip| {
        province.for_each_row(clip, |y, row| {
            for (value, pixel) in row.iter_mut().zip(&image.row(y)[clip.left as usize..]) {
                let alpha = (pixel >> 24) as i32;
                let new = match threshold {
                    ..0 => alpha,
                    _ if alpha >= threshold => matched,
                    _ => otherwise,
                };
                if let Ok(new) = u8::try_from(new) {
                    *value = new;
                }
            }
        });
    })?;
    Ok(Value::Void)
}

pub fn register_alpha(global: &Object) {
    ClassBuilder::extend(global, "Layer")
        .method("copyRightBlueToLeftAlpha", |call| {
            apply_all(call, |image| {
                let half = image.width() / 2;
                let source = image.crop(Rect::new(half, 0, half, image.height()));
                image.copy_blue_to_alpha(&source, (0, 0));
            })
        })
        .method("copyBottomBlueToTopAlpha", |call| {
            apply_all(call, |image| {
                let half = image.height() / 2;
                let source = image.crop(Rect::new(0, half, image.width(), half));
                image.copy_blue_to_alpha(&source, (0, 0));
            })
        })
        .method("fillAlpha", |call| {
            apply(call, |image, area| image.fill_alpha(area, 255))
        })
        .method("copyAlphaToProvince", copy_alpha_to_province)
        .method("clipAlphaRect", clip_alpha_rect);
}

fn shrink_copy(call: &Call) -> Result<Value> {
    call.require(9)?;
    let target: [f64; 4] = [call.get(0)?, call.get(1)?, call.get(2)?, call.get(3)?];
    let source = source(call.arg(4))?.image;
    let area = Rect::new(call.get(5)?, call.get(6)?, call.get(7)?, call.get(8)?);
    let is_smaller =
        f64::from(area.width()) >= target[2].floor() && f64::from(area.height()) >= target[3].floor();
    if area.is_empty() || target[2] <= 0.0 || target[3] <= 0.0 || !is_smaller {
        return Err(Error::message("縮小できない大きさです"));
    }
    apply_all(call, |image| image.shrink(target, &source, area))
}

fn shrink_copy_fast(call: &Call) -> Result<Value> {
    call.require(2)?;
    let source = source(call.arg(0))?.image;
    let step_x: i32 = call.get(1)?;
    let step_y = match call.get_or(2, 0)? {
        0 => step_x,
        step => step,
    };
    if step_x <= 0 || step_y <= 0 {
        return Err(Error::message("縮小できない大きさです"));
    }
    let shrunk = source.shrunk(step_x, step_y);
    call.this()?
        .call("setImageSize", &[shrunk.width().into(), shrunk.height().into()])?;
    apply_all(call, |image| *image = shrunk)
}

pub fn register_shrink(global: &Object) {
    ClassBuilder::extend(global, "Layer")
        .method("shrinkCopy", shrink_copy)
        .method("shrinkCopyFast", shrink_copy_fast);
}

fn different_area(call: &Call) -> Result<Value> {
    let (own, base) = (image(&*this(call)?)?, source(call.arg(0))?.image);
    if own.bounds() != base.bounds() {
        return Err(Error::message("画像の大きさが違います"));
    }
    let area = own.content_area(|x, y, pixel| {
        let other = base.row(y)[x as usize];
        pixel != other && (pixel | other) >> 24 != 0
    });
    Ok(area_value(area))
}

/// 同じ画素と違う画素を、指定した色で塗り、違う画素の数を返す。
fn mark_difference(call: &Call) -> Result<Value> {
    call.require(1)?;
    let base = source(call.arg(0))?.image;
    let color = |index: usize| -> Result<Option<u32>> {
        let value = call.arg(index);
        Ok((!value.is_void())
            .then(|| value.int())
            .transpose()?
            .map(|color| color as u32))
    };
    let (same, different) = (color(1)?, color(2)?);
    let this = this(call)?;
    let mut count = 0;
    let mut result = image(&this)?;
    if result.bounds() != base.bounds() {
        return Err(Error::message("レイヤーの大きさが違います"));
    }
    for (pixel, base) in result.pixels_mut().iter_mut().zip(base.pixels()) {
        // 透明な画素は、色が違っても同じとみなす。
        let is_same = *pixel == *base || (*pixel | *base) >> 24 == 0;
        count += i64::from(!is_same);
        if let Some(color) = if is_same { same } else { different } {
            *pixel = color;
        }
    }
    if same.or(different).is_some() {
        this.show_image(&result)?;
    }
    Ok(count.into())
}

/// 引数 (左、上、幅、高さ) の、画像の内側にある範囲。
fn given_area(call: &Call, image: &Bitmap) -> Result<Option<Rect>> {
    let area = Rect::new(call.get(0)?, call.get(1)?, call.get(2)?, call.get(3)?);
    Ok(Some(area.intersect(&image.bounds())).filter(|area| !area.is_empty()))
}

fn pixels_in(image: &Bitmap, area: Rect) -> impl Iterator<Item = u32> {
    (area.top..area.bottom).flat_map(move |y| {
        let line = &image.row(y)[area.left as usize..area.right as usize];
        line.iter().copied()
    })
}

/// 成分ごとの平均。`bias` は、割る前に足す量の、画素数に対する割合の分母。0 なら切り捨てる。
fn average(pixels: impl Iterator<Item = u32>, bias: u64) -> u32 {
    let (mut sums, mut count) = ([0u64; 4], 0u64);
    for pixel in pixels {
        for (sum, part) in sums.iter_mut().zip(pixel.to_le_bytes()) {
            *sum += u64::from(part);
        }
        count += 1;
    }
    let bias = count.checked_div(bias).unwrap_or(0);
    u32::from_le_bytes(sums.map(|sum| ((sum + bias) / count) as u8))
}

/// 画像を見分けるための、FNV-1a のハッシュ値。
fn finger_print(image: &Bitmap, ignores_transparent: bool) -> u64 {
    let add = |hash: u64, byte: u8| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
    let pixels = image.pixels().iter().flat_map(|pixel| {
        let is_ignored = ignores_transparent && pixel >> 24 == 0;
        if is_ignored { [0; 4] } else { pixel.to_le_bytes() }
    });
    let sizes = image
        .width()
        .to_be_bytes()
        .into_iter()
        .zip(image.height().to_be_bytes());
    pixels
        .chain(sizes.flat_map(|(width, height)| [width, height]))
        .fold(0xcbf2_9ce4_8422_2325, add)
}

/// 画像を縦横それぞれの数に区切り、区切りごとの平均の色を並べる。
fn shrunk_colors(call: &Call) -> Result<Value> {
    let (columns, rows) = (call.get_or(0, 16)?, call.get_or(1, 16)?);
    if columns <= 0 || rows <= 0 {
        return Err(Error::InvalidParameter);
    }
    let image = image(&*this(call)?)?;
    let step = |length: i32, count: i32| (length + count - 1) / count;
    let (width, height) = (step(image.width(), columns), step(image.height(), rows));
    let mut bytes = Vec::new();
    for top in (0..image.height()).step_by(height as usize) {
        for left in (0..image.width()).step_by(width as usize) {
            let area = Rect::new(left, top, width, height).intersect(&image.bounds());
            let shown = pixels_in(&image, area).map(|pixel| if pixel >> 24 == 0 { 0 } else { pixel });
            bytes.extend(average(shown, 2).to_le_bytes());
        }
    }
    Ok(Value::Octet(bytes.into()))
}

fn save_image(call: &Call) -> Result<Value> {
    let this = this(call)?;
    let bytes = encode_png(&image(&this)?, true)?;
    engine()
        .storage
        .borrow_mut()
        .write(&call.get::<String>(0)?, &bytes)?;
    Ok(Value::Void)
}

pub fn register_save(global: &Object) {
    ClassBuilder::extend(global, "Layer")
        .method("saveLayerImagePng", save_image)
        // 書き出しは PNG だけに対応する。読み込みは中身で形式を見分けるため、名前はそのままでよい。
        .method("saveLayerImageTlg5", save_image)
        .method("getCropRect", |call| {
            Ok(area_value(
                image(&*this(call)?)?.content_area(|_, _, pixel| pixel >> 24 != 0),
            ))
        })
        .method("getCropRectZero", |call| {
            Ok(area_value(
                image(&*this(call)?)?.content_area(|_, _, pixel| pixel != 0),
            ))
        })
        .method("getDiffRect", different_area)
        .method("getDiffPixel", mark_difference)
        .method("isBlank", |call| {
            call.require(4)?;
            let image = image(&*this(call)?)?;
            // 原作と同じく、青の成分だけを調べる。
            let is_blank = given_area(call, &image)?.is_none_or(|area| {
                let mut pixels = pixels_in(&image, area);
                pixels.all(|pixel| pixel & 0xff == 0)
            });
            Ok(is_blank.into())
        })
        .method("getAverageColor", |call| {
            call.require(4)?;
            let image = image(&*this(call)?)?;
            let area = given_area(call, &image)?
                .ok_or_else(|| Error::message("レイヤーの範囲が正しくありません"))?;
            // 原作と同じく、上位から青、緑、赤、不透明度の順に並べる。
            Ok((average(pixels_in(&image, area), 0).swap_bytes() as i32).into())
        })
        .method("getFingerPrintValue", |call| {
            let ignores_transparent = call.get_or(0, true)?;
            Ok((finger_print(&image(&*this(call)?)?, ignores_transparent) as i64).into())
        })
        .method("getShrinkVectorOctet", shrunk_colors)
        .method("oozeColor", |call| {
            call.require(1)?;
            let (level, threshold, fill) = (call.get(0)?, call.get_or(1, 1)?, call.get_or::<u32>(2, 0)?);
            if level <= 0 {
                return Err(Error::message("回数は 1 以上にしてください"));
            }
            apply_all(call, |image| image.ooze_color(level, threshold, fill))
        })
        .method("copyBlueToAlpha", |call| {
            let source = source(call.arg(0))?.image;
            apply_all(call, |image| image.copy_blue_to_alpha(&source, (0, 0)))
        })
        .method("clearAlpha", |call| {
            // 不透明度がしきい値以下の画素を、指定した色にする。
            let (threshold, color) = (call.get_or::<u32>(0, 0)?, call.get_or::<u32>(1, 0)?);
            apply_all(call, |image| {
                image
                    .pixels_mut()
                    .iter_mut()
                    .filter(|pixel| **pixel >> 24 <= threshold)
                    .for_each(|pixel| *pixel = color & 0x00ff_ffff);
            })
        });
}
