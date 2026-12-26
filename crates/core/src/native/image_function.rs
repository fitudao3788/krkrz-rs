//! `Bitmap` に直接描く `ImageFunction` クラス。描く処理は、レイヤーのものを使う。

use krkrz_graphics::Rect;
use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use super::{
    bitmap::ScriptBitmap,
    font::ScriptFont,
    layer::{
        DrawFace, Layer, LayerType, Source, corners, face_from_number, gamma, script_glyph, source,
        stretch_option, text_style,
    },
    rect::{new_rect, rect_of},
};
use crate::engine::engine;

/// `value` の画像を、描き先のレイヤーに見立てて描く。変わった範囲を返す。
fn draw_on(
    value: &Value,
    face: DrawFace,
    holds_alpha: bool,
    clip: Option<Rect>,
    draw: impl FnOnce(&Layer) -> Result<()>,
) -> Result<Value> {
    let bitmap = value.as_object().and_then(Object::native::<ScriptBitmap>);
    let bitmap = bitmap.ok_or_else(|| Error::message("Bitmap クラスのオブジェクトを指定してください"))?;
    let layer = Layer::on_bitmap(bitmap.take(), face, holds_alpha, clip);
    let result = draw(&layer);
    let (image, changed) = layer.into_bitmap();
    bitmap.replace(image);
    result?;
    if changed.is_empty() {
        Ok(Value::Void)
    } else {
        new_rect(changed)
    }
}

fn face(call: &Call, index: usize) -> Result<DrawFace> {
    Ok(face_from_number(call.get_or(index, 0)?).unwrap_or(DrawFace::Alpha))
}

fn area(call: &Call, index: usize) -> Result<Option<Rect>> {
    call.given(index)
        .filter(|value| value.as_object().is_some())
        .map(rect_of)
        .transpose()
}

/// 重ね方を省略したときは、不透明度に従って重ねる。
fn plain_source(call: &Call, index: usize) -> Result<Source> {
    Ok(Source {
        kind: LayerType::ALPHA,
        ..source(call.arg(index))?
    })
}

fn operate_affine(call: &Call) -> Result<Value> {
    call.require(8)?;
    let source = plain_source(call, 1)?;
    let from = area(call, 8)?.unwrap_or(source.image.bounds());
    let corners = corners(call, 2, from, call.get_or(10, true)?)?;
    draw_on(
        call.arg(0),
        face(call, 12)?,
        call.arg(15).truthy(),
        area(call, 9)?,
        |layer| {
            let blend = layer.blend(
                &source,
                call.get_or(11, LayerType::ALPHA.0)?,
                call.get_or(13, 255)?,
            )?;
            layer.affine(&source.image, from, corners, blend, call.get_or(14, 0)?, false)
        },
    )
}

fn operate_rect(call: &Call) -> Result<Value> {
    call.require(4)?;
    let source = plain_source(call, 3)?;
    let from = area(call, 4)?.unwrap_or(source.image.bounds());
    draw_on(
        call.arg(0),
        face(call, 7)?,
        call.arg(9).truthy(),
        area(call, 5)?,
        |layer| {
            let blend = layer.blend(&source, call.get_or(6, LayerType::ALPHA.0)?, call.get_or(8, 255)?)?;
            layer.draw_image((call.get(1)?, call.get(2)?), &source.image, from, blend)
        },
    )
}

fn operate_stretch(call: &Call) -> Result<Value> {
    call.require(2)?;
    let source = plain_source(call, 1)?;
    let from = area(call, 3)?.unwrap_or(source.image.bounds());
    draw_on(
        call.arg(0),
        face(call, 6)?,
        call.arg(9).truthy(),
        area(call, 4)?,
        |layer| {
            let dest = area(call, 2)?.unwrap_or(layer.image_bounds());
            let kind = call.get_or(8, 0)?;
            let blend = layer.blend(&source, call.get_or(5, LayerType::ALPHA.0)?, call.get_or(7, 255)?)?;
            layer.stretch(
                dest,
                &source.image,
                from,
                blend,
                kind,
                stretch_option(call, 10, kind)?,
            )
        },
    )
}

fn draw_text(call: &Call) -> Result<Value> {
    call.require(6)?;
    let font = call.arg(1).as_object().and_then(Object::native::<ScriptFont>);
    let font = font.ok_or_else(|| Error::message("Font クラスのオブジェクトを指定してください"))?;
    let font = engine().fonts.open(&font.spec());
    let text = call.arg(4).string()?;
    let style = text_style(call, 5, Some(8))?;
    draw_on(
        call.arg(0),
        face(call, 8)?,
        call.arg(14).truthy(),
        area(call, 15)?,
        |layer| {
            let (surface, position) = (layer.draw_surface()?, (call.get(2)?, call.get(3)?));
            layer.edit_image(|image, clip| {
                font.draw_text(image, clip, position, text.units(), &style, surface)
            })
        },
    )
}

fn draw_glyph(call: &Call) -> Result<Value> {
    call.require(5)?;
    let glyph = script_glyph(call.arg(3))?;
    let style = text_style(call, 4, Some(7))?;
    draw_on(
        call.arg(0),
        face(call, 7)?,
        call.arg(13).truthy(),
        area(call, 14)?,
        |layer| layer.draw_glyph((call.get(1)?, call.get(2)?), &glyph, &style),
    )
}

fn adjust_gamma(call: &Call) -> Result<Value> {
    if call.args.len() <= 1 {
        return Ok(Value::Void);
    }
    let gammas = [gamma(call, 1)?, gamma(call, 4)?, gamma(call, 7)?];
    let is_premultiplied = call.arg(11).truthy();
    draw_on(call.arg(0), DrawFace::Alpha, false, area(call, 10)?, |layer| {
        layer.edit_image(|image, clip| {
            image.adjust_gamma(clip, gammas, is_premultiplied);
            clip
        })
    })
}

pub fn register(global: &Object) {
    ClassBuilder::new("ImageFunction", |_| {})
        .constructor(|_| Ok(Value::Void))
        .static_method("operateAffine", operate_affine)
        .static_method("operateRect", operate_rect)
        .static_method("operateStretch", operate_stretch)
        .static_method("flipLR", |call| {
            draw_on(call.arg(0), DrawFace::Alpha, false, area(call, 1)?, |layer| {
                layer.edit_image(|image, clip| {
                    image.flip_horizontal(clip);
                    clip
                })
            })
        })
        .static_method("flipUD", |call| {
            draw_on(call.arg(0), DrawFace::Alpha, false, area(call, 1)?, |layer| {
                layer.edit_image(|image, clip| {
                    image.flip_vertical(clip);
                    clip
                })
            })
        })
        .static_method("adjustGamma", adjust_gamma)
        .static_method("doBoxBlur", |call| {
            let (x, y) = (call.get_or(1, 1)?, call.get_or(2, 1)?);
            let with_alpha = call.get_or(4, true)?;
            draw_on(call.arg(0), DrawFace::Alpha, false, area(call, 3)?, |layer| {
                layer.edit_image(|image, clip| {
                    image.box_blur(clip, x, y, with_alpha);
                    clip
                })
            })
        })
        .static_method("doGrayScale", |call| {
            draw_on(call.arg(0), DrawFace::Alpha, false, area(call, 1)?, |layer| {
                layer.edit_image(|image, clip| {
                    image.gray_scale(clip);
                    clip
                })
            })
        })
        .static_method("fillRect", |call| {
            call.require(2)?;
            let with_alpha = call.get_or(3, true)?;
            let face = if with_alpha {
                DrawFace::Alpha
            } else {
                DrawFace::Opaque
            };
            draw_on(call.arg(0), face, !with_alpha, area(call, 4)?, |layer| {
                layer.fill_rect(
                    area(call, 2)?.unwrap_or(layer.image_bounds()),
                    call.get::<i64>(1)? as u32,
                )
            })
        })
        .static_method("colorRect", |call| {
            call.require(2)?;
            draw_on(call.arg(0), face(call, 4)?, false, area(call, 5)?, |layer| {
                let area = area(call, 3)?.unwrap_or(layer.image_bounds());
                layer.color_rect(area, call.get::<i64>(1)? as u32, call.get_or(2, 255)?)
            })
        })
        .static_method("drawText", draw_text)
        .static_method("drawGlyph", draw_glyph)
        .register(global);
}
