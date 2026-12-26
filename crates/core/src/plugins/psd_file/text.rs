//! 文字のレイヤーの、本文と書式と配置。

use std::rc::Rc;

use krkrz_graphics::psd::{Paragraph, ParagraphEdit, Psd, RunEdit, TextInfo, TextRun};
use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use super::{
    PsdFile,
    convert::{dictionary, elements, int, list, member, reals},
    no_data, psd,
};

pub fn info(text: &TextInfo) -> Value {
    let orientation = if text.is_vertical {
        "vertical"
    } else {
        "horizontal"
    };
    let info = dictionary([
        ("text", text.text.as_str().into()),
        ("orientation", orientation.into()),
        ("transform", list(text.transform.into_iter())),
        ("justification", int(text.justification())),
    ]);
    if !text.runs.is_empty() {
        info.define("runs", list(text.runs.iter().map(run)));
    }
    if !text.paragraphs.is_empty() {
        info.define("paragraphs", list(text.paragraphs.iter().map(paragraph)));
    }
    info.into()
}

fn run(run: &TextRun) -> Object {
    let info = dictionary([
        ("length", int(run.length)),
        ("font", run.font.as_str().into()),
        ("size_px", run.size.into()),
        ("tracking", int(run.tracking)),
        ("kerning", int(run.kerning)),
        ("auto_kerning", int(run.has_auto_kerning)),
        ("bold", int(run.is_bold)),
        ("italic", int(run.is_italic)),
        ("underline", int(run.is_underlined)),
    ]);
    if let Some(color) = run.color {
        info.define("color", list(color.into_iter()));
    }
    info
}

fn paragraph(paragraph: &Paragraph) -> Object {
    dictionary([
        ("length", int(paragraph.length)),
        ("justification", int(paragraph.justification)),
    ])
}

fn style(value: &Value) -> Result<RunEdit> {
    let integer = |name: &str| -> Result<Option<i32>> {
        member(value, name)?
            .map(|value| Ok(value.int()? as i32))
            .transpose()
    };
    let flag = |name: &str| integer(name).map(|value| value.map(|value| value != 0));
    let colors = member(value, "color")?.map(|color| reals(&color)).transpose()?;
    let font = member(value, "font")?.map(|font| font.string()).transpose()?;
    Ok(RunEdit {
        length: integer("length")?.unwrap_or(0),
        font: font.map(|font| font.to_string()),
        size: member(value, "size_px")?.map(|size| size.real()).transpose()?,
        // 不透明度は省ける。
        color: colors.filter(|parts| !parts.is_empty()).map(|parts| {
            let mut color = [0.0, 0.0, 0.0, 1.0];
            color
                .iter_mut()
                .zip(parts)
                .for_each(|(value, part)| *value = part);
            color
        }),
        tracking: integer("tracking")?,
        kerning: integer("kerning")?,
        is_bold: flag("bold")?,
        is_italic: flag("italic")?,
        is_underlined: flag("underline")?,
    })
}

fn paragraph_edit(value: &Value) -> Result<ParagraphEdit> {
    let integer = |name: &str| -> Result<Option<i32>> {
        member(value, name)?
            .map(|value| Ok(value.int()? as i32))
            .transpose()
    };
    Ok(ParagraphEdit {
        length: integer("length")?.unwrap_or(0),
        justification: integer("justification")?,
    })
}

/// 辞書を並べた配列を読む。
fn read_all<T>(value: &Value, read: fn(&Value) -> Result<T>) -> Result<Vec<T>> {
    let values = elements(value).unwrap_or_default();
    let dictionaries = values.iter().filter(|value| value.as_object().is_some());
    dictionaries.map(read).collect()
}

type Outcome<T> = std::result::Result<T, &'static str>;

/// 先頭の引数の番号のレイヤーを書き換える。
fn edit(call: &Call, change: impl FnOnce(&mut Psd, usize) -> Outcome<()>) -> Result<Value> {
    let file: Rc<PsdFile> = call.native()?;
    let index = index(call)?;
    let result = file.change(|psd| change(psd, index)).ok_or_else(no_data)?;
    result.map(|()| Value::Void).map_err(Error::message)
}

fn read<T>(call: &Call, read: impl FnOnce(&krkrz_graphics::psd::Layer) -> Outcome<T>) -> Result<T> {
    let psd = psd(call)?;
    let layer = psd.layers.get(index(call)?).ok_or("layer index out of range");
    layer.and_then(read).map_err(Error::message)
}

/// 範囲の外の番号は、どのレイヤーでもないものにする。
fn index(call: &Call) -> Result<usize> {
    Ok(usize::try_from(call.get::<i64>(0)?).unwrap_or(usize::MAX))
}

pub fn register(class: ClassBuilder) -> ClassBuilder {
    class
        .method("setLayerText", |call| {
            let text: String = call.get(1)?;
            edit(call, |psd, index| psd.set_text(index, &text, &[], &[]))
        })
        .method("setLayerRunStyle", |call| {
            let run = usize::try_from(call.get::<i64>(1)?).unwrap_or(usize::MAX);
            let style = style(call.arg(2))?;
            edit(call, |psd, index| psd.set_run_style(index, run, &style))
        })
        .method("setLayerRichText", |call| {
            call.require(2)?;
            let text: String = call.get(1)?;
            let runs = read_all(call.arg(2), style)?;
            let paragraphs = read_all(call.arg(3), paragraph_edit)?;
            edit(call, |psd, index| psd.set_text(index, &text, &runs, &paragraphs))
        })
        .method("setLayerJustification", |call| {
            let justification = call.get(1)?;
            let paragraph = usize::try_from(call.get_or::<i64>(2, -1)?).ok();
            edit(call, |psd, index| {
                psd.set_justification(index, justification, paragraph)
            })
        })
        .method("getLayerFonts", |call| {
            Ok(list(read(call, |layer| layer.fonts())?.into_iter()))
        })
        .method("getLayerTextTransform", |call| {
            Ok(list(read(call, |layer| layer.text_transform())?.into_iter()))
        })
        .method("setLayerTextTransform", |call| {
            let transform = reals(call.arg(1))?.first_chunk().copied();
            let transform =
                transform.ok_or_else(|| Error::message("transform must be an array of 6 numbers"))?;
            edit(call, |psd, index| psd.set_text_transform(index, transform))
        })
        .method("moveTextLayer", |call| {
            let offset = (call.get(1)?, call.get(2)?);
            edit(call, |psd, index| psd.move_text(index, offset))
        })
        .method("getLayerTextBounds", |call| {
            let [left, top, right, bottom] = read(call, |layer| layer.text_bounds())?.map(Value::from);
            Ok(dictionary([("left", left), ("top", top), ("right", right), ("bottom", bottom)]).into())
        })
        .method("setLayerTextBounds", |call| {
            let bounds = [call.get(1)?, call.get(2)?, call.get(3)?, call.get(4)?];
            edit(call, |psd, index| psd.set_text_bounds(index, bounds))
        })
}
