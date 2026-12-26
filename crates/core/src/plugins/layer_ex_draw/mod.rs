//! `layerExDraw.dll`。GDI+ に似た図形と文字の描画。

mod brush;
mod canvas;
mod compound;
mod emf;
mod hatch;
mod metafile;
mod pen;
mod reader;
mod shape;

use std::{
    cell::{Cell, RefCell},
    io::Read,
    rc::Rc,
};

use krkrz_graphics::{Bitmap, Rect, load::encode_png};
use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value};
use tiny_skia::{FillRule, PathBuilder};

use self::{
    brush::Brush,
    canvas::{Canvas, Paint},
    emf::{Emf, is_emf},
    pen::Pen,
    shape::{SHAPES, add_shape},
};
use crate::{
    engine::engine,
    font::FontSpec,
    native::layer::{Layer, source},
};

#[derive(Default)]
struct Appearance(RefCell<Vec<Paint>>);

impl Native for Appearance {}

#[derive(Default)]
struct ScriptFont {
    face: RefCell<String>,
    size: Cell<f64>,
    style: Cell<i32>,
}

impl Native for ScriptFont {}

/// `GdiPlus.Image` が持つもの。
#[derive(Clone)]
enum Picture {
    Bitmap(Bitmap),
    Emf(Rc<Emf>),
}

impl Picture {
    /// 左、上、幅、高さ。
    fn bounds(&self) -> [f32; 4] {
        match self {
            Self::Bitmap(image) => [0.0, 0.0, image.width() as f32, image.height() as f32],
            Self::Emf(emf) => emf.bounds,
        }
    }
}

#[derive(Default)]
struct ScriptImage(RefCell<Option<Picture>>);

impl Native for ScriptImage {}

#[derive(Default)]
struct ScriptPath(RefCell<PathBuilder>);

impl Native for ScriptPath {}

fn member(object: &Object, name: &str) -> Option<Value> {
    object.slot(&name.into()).filter(|value| !value.is_void())
}

fn number(value: &Value) -> Result<f32> {
    Ok(value.real()? as f32)
}

/// 配列か、`names` をメンバーに持つ辞書。
fn numbers<const N: usize>(value: &Value, names: [&str; N]) -> Result<[f32; N]> {
    let object = value.object()?;
    let mut result = [0.0; N];
    for (index, name) in names.into_iter().enumerate() {
        let item = object
            .items()
            .and_then(|items| items.borrow().get(index).cloned());
        let item = item.or_else(|| member(object, name)).unwrap_or_default();
        result[index] = number(&item)?;
    }
    Ok(result)
}

fn points(value: &Value) -> Result<Vec<[f32; 2]>> {
    let items = value
        .object()?
        .items()
        .map(|items| items.borrow().clone())
        .unwrap_or_default();
    items.iter().map(|item| numbers(item, ["x", "y"])).collect()
}

impl ScriptFont {
    fn spec(&self) -> FontSpec {
        let style = self.style.get();
        FontSpec {
            face: self.face.borrow().as_str().into(),
            height: self.size.get().round() as i32,
            bold: style & 1 != 0,
            italic: style & 2 != 0,
            underline: style & 4 != 0,
            strikeout: style & 8 != 0,
            ..FontSpec::default()
        }
    }
}

fn new_area(global_name: &str, values: &[f32]) -> Result<Value> {
    let class = krkrz_tjs2::global().get("GdiPlus")?.object()?.get(global_name)?;
    let args: Vec<Value> = values
        .iter()
        .map(|value| Value::from(f64::from(*value)))
        .collect();
    class.object()?.create(&args)
}

fn paints(value: &Value) -> Result<Vec<Paint>> {
    let missing = || Error::message("GdiPlus.Appearance クラスのオブジェクトを指定してください");
    let appearance = value
        .as_object()
        .and_then(Object::native::<Appearance>)
        .ok_or_else(missing)?;
    let paints = appearance.0.borrow().clone();
    Ok(paints)
}

/// `start` 番目からの `N` 個の引数。
fn values<const N: usize>(call: &Call, start: usize) -> Result<[f32; N]> {
    let mut result = [0.0; N];
    for (index, value) in result.iter_mut().enumerate() {
        *value = call.get::<f64>(start + index)? as f32;
    }
    Ok(result)
}

fn script_font(value: &Value) -> Result<Rc<ScriptFont>> {
    let missing = || Error::message("GdiPlus.Font クラスのオブジェクトを指定してください");
    value
        .as_object()
        .and_then(Object::native::<ScriptFont>)
        .ok_or_else(missing)
}

/// GDI+ は、文字列の左右に文字の大きさの 6 分の 1 の余白をとる。
fn padding(font: &ScriptFont) -> f32 {
    font.size.get() as f32 / 6.0
}

fn draw_text(call: &Call) -> Result<Value> {
    call.require(5)?;
    let font = script_font(call.arg(0))?;
    let [x, y] = values(call, 2)?;
    let text = call.arg(4).string()?;
    let (path, _) = engine()
        .fonts
        .open(&font.spec())
        .outline(text.units(), (x + padding(&font), y));
    Canvas::of(call)?.draw_path(
        &*call.native::<Layer>()?,
        paints(call.arg(1))?,
        path.finish(),
        FillRule::Winding,
    )
}

fn measure(call: &Call) -> Result<Value> {
    call.require(2)?;
    let font = script_font(call.arg(0))?;
    let text = call.arg(1).string()?;
    let (_, width) = engine()
        .fonts
        .open(&font.spec())
        .outline(text.units(), (0.0, 0.0));
    new_area(
        "RectF",
        &[
            0.0,
            0.0,
            width + padding(&font) * 2.0,
            font.size.get() as f32 * 1.2,
        ],
    )
}

/// 中身が EMF なら読み込む。
fn load_emf(name: &str) -> Result<Option<Rc<Emf>>> {
    const HEAD: usize = 44;
    let engine = engine();
    let mut storage = engine.storage.borrow_mut();
    if storage.find(name).is_none() {
        return Ok(None);
    }
    let mut file = storage.open(name)?;
    let mut bytes = Vec::new();
    file.by_ref().take(HEAD as u64).read_to_end(&mut bytes)?;
    if !is_emf(&bytes) {
        return Ok(None);
    }
    file.read_to_end(&mut bytes)?;
    Emf::new(bytes)
        .map(|emf| Some(Rc::new(emf)))
        .ok_or_else(|| Error::message(format!("{name} を読み込めません")))
}

fn picture_of(value: &Value) -> Result<Picture> {
    if let Some(image) = value.as_object().and_then(Object::native::<ScriptImage>) {
        return image
            .0
            .borrow()
            .clone()
            .ok_or_else(|| Error::message("画像が読み込まれていません"));
    }
    if value.as_object().is_some() {
        return Ok(Picture::Bitmap(source(value)?.image));
    }
    let name = value.string()?.to_string();
    if let Some(emf) = load_emf(&name)? {
        return Ok(Picture::Emf(emf));
    }
    let image = engine().images.load(&name, 0x1fff_ffff)?;
    Ok(Picture::Bitmap(image.bitmap().clone()))
}

/// `from` は、左、上、幅、高さ。
fn draw_image(call: &Call, picture: &Picture, from: [f32; 4], corners: [(f64, f64); 3]) -> Result<Value> {
    let (image, from, corners) = match picture {
        Picture::Bitmap(image) => {
            let [x, y, width, height] = from.map(|value| value as i32);
            (image.clone(), Rect::new(x, y, width, height), corners)
        }
        Picture::Emf(emf) => {
            let [origin, right, below] = corners;
            let side = |end: (f64, f64)| (end.0 - origin.0, end.1 - origin.1);
            let sides = [side(right), side(below)];
            let [width, height] = sides.map(|(x, y)| x.hypot(y));
            if width <= 0.0 || height <= 0.0 {
                return new_area("RectF", &[0.0; 4]);
            }
            // 端の画素が欠けないように、切り上げた大きさで描く。
            let [columns, rows] = [width.ceil(), height.ceil()];
            let (across, down) = (columns / width, rows / height);
            let from = [from[0], from[1], from[2] * across as f32, from[3] * down as f32];
            let image = emf.render(from, columns as i32, rows as i32);
            let end = |side: (f64, f64), rate: f64| (origin.0 + side.0 * rate, origin.1 + side.1 * rate);
            let bounds = image.bounds();
            (
                image,
                bounds,
                [origin, end(sides[0], across), end(sides[1], down)],
            )
        }
    };
    Canvas::of(call)?.draw_image(&*call.native::<Layer>()?, image, from, corners)
}

fn upright(x: f64, y: f64, width: f64, height: f64) -> [(f64, f64); 3] {
    [(x, y), (x + width, y), (x, y + height)]
}

fn register_layer(global: &Object) {
    let mut builder = ClassBuilder::extend(global, "Layer")
        .method("drawPathString", draw_text)
        .method("drawString", draw_text)
        .method("measureString", measure)
        .method("measureStringInternal", measure)
        .method("drawPath", |call| {
            let path = call.arg(1).as_object().and_then(Object::native::<ScriptPath>);
            let path =
                path.ok_or_else(|| Error::message("GdiPlus.Path クラスのオブジェクトを指定してください"))?;
            let path = path.0.borrow().clone().finish();
            Canvas::of(call)?.draw_path(
                &*call.native::<Layer>()?,
                paints(call.arg(0))?,
                path,
                FillRule::EvenOdd,
            )
        })
        .method("clear", |call| {
            Canvas::of(call)?.clear(&*call.native::<Layer>()?, call.get(0)?)
        })
        .method("drawImage", |call| {
            let picture = picture_of(call.arg(2))?;
            let [left, top, width, height] = picture.bounds();
            let (x, y) = (
                call.get::<f64>(0)? + f64::from(left),
                call.get::<f64>(1)? + f64::from(top),
            );
            draw_image(
                call,
                &picture,
                [0.0, 0.0, width, height],
                upright(x, y, width.into(), height.into()),
            )
        })
        .method("drawImageRect", |call| {
            let from: [f32; 4] = values(call, 3)?;
            let (x, y) = (call.get(0)?, call.get(1)?);
            draw_image(
                call,
                &picture_of(call.arg(2))?,
                from,
                upright(x, y, from[2].into(), from[3].into()),
            )
        })
        .method("drawImageStretch", |call| {
            let from = values(call, 5)?;
            let corners = upright(call.get(0)?, call.get(1)?, call.get(2)?, call.get(3)?);
            draw_image(call, &picture_of(call.arg(4))?, from, corners)
        })
        .method("drawImageAffine", |call| {
            let from: [f32; 4] = values(call, 1)?;
            let value = |index: usize| call.get::<f64>(6 + index);
            let [a, b, c, d, e, f] = [value(0)?, value(1)?, value(2)?, value(3)?, value(4)?, value(5)?];
            let corners = if call.arg(5).truthy() {
                let (width, height) = (f64::from(from[2]), f64::from(from[3]));
                [
                    (e, f),
                    (a * width + e, b * width + f),
                    (c * height + e, d * height + f),
                ]
            } else {
                [(a, b), (c, d), (e, f)]
            };
            draw_image(call, &picture_of(call.arg(0))?, from, corners)
        })
        .method("saveImage", |call| {
            let image = call
                .native::<Layer>()?
                .image()
                .ok_or_else(|| Error::message("画像のないレイヤーです"))?;
            engine()
                .storage
                .borrow_mut()
                .write(&call.get::<String>(0)?, &encode_png(&image, true)?)?;
            Ok(true.into())
        });
    builder = builder
        .method("redrawRecord", |call| {
            Ok(Canvas::of(call)?.redraw(&*call.native::<Layer>()?)?.into())
        })
        .method("saveRecord", |call| {
            Ok(Canvas::of(call)?.save_record(&call.get::<String>(0)?)?.into())
        })
        .method("loadRecord", |call| {
            let layer = call.native::<Layer>()?;
            Ok(Canvas::of(call)?
                .load_record(&layer, &call.get::<String>(0)?)?
                .into())
        })
        .method("getRecordImage", |call| {
            if !Canvas::of(call)?.redraw(&*call.native::<Layer>()?)? {
                return Ok(Value::Void);
            }
            new_image(call.native::<Layer>()?.image().map(Picture::Bitmap))
        })
        .method("getColorRegionRects", |call| {
            let image = call
                .native::<Layer>()?
                .image()
                .unwrap_or_else(|| Bitmap::new(1, 1, 0));
            let area = |area: Rect| {
                Object::array(
                    [area.left, area.top, area.width(), area.height()]
                        .map(Value::from)
                        .to_vec(),
                )
                .into()
            };
            Ok(Object::array(regions(&image, call.get(0)?).into_iter().map(area).collect()).into())
        })
        .property(
            "record",
            |call| Ok(Canvas::of(call)?.is_recording().into()),
            |call| {
                Canvas::of(call)?.set_recording(call.arg(0).truthy());
                Ok(Value::Void)
            },
        )
        .property(
            "smoothingMode",
            |call| Ok(Canvas::of(call)?.smoothing.get().into()),
            |call| {
                Canvas::of(call)?.smoothing.set(call.get(0)?);
                Ok(Value::Void)
            },
        )
        .property(
            "textRenderingHint",
            |call| Ok(Canvas::of(call)?.text_hint.get().into()),
            |call| {
                Canvas::of(call)?.text_hint.set(call.get(0)?);
                Ok(Value::Void)
            },
        )
        .property(
            "updateWhenDraw",
            |call| Ok(Canvas::of(call)?.updates.get().into()),
            |call| {
                Canvas::of(call)?.updates.set(call.arg(0).truthy());
                Ok(Value::Void)
            },
        );
    let class = builder.register(global);
    for name in SHAPES {
        let draw = Object::closure(move |call| {
            let mut path = PathBuilder::new();
            add_shape(name, call, 1, &mut path)?;
            Canvas::of(call)?.draw_path(
                &*call.native::<Layer>()?,
                paints(call.arg(0))?,
                path.finish(),
                FillRule::EvenOdd,
            )
        });
        class.define(name, Value::bound(draw, None));
    }
    for change in ["set", "reset", "rotate", "scale", "translate"] {
        for target in ["Transform", "ViewTransform"] {
            let name = format!("{change}{target}");
            let own_name = name.clone();
            let run = Object::closure(move |call| {
                Canvas::of(call)?.change_transform(call, &own_name)?;
                Ok(Value::Void)
            });
            class.define(&name, Value::bound(run, None));
        }
    }
}

/// `color` の画素だけを覆う、重ならない範囲。上下に続く同じ幅の行はまとめる。
fn regions(image: &Bitmap, color: u32) -> Vec<Rect> {
    let mut done = Vec::new();
    let mut open: Vec<Rect> = Vec::new();
    for y in 0..image.height() {
        let mut runs = Vec::new();
        let mut x = 0;
        for run in image
            .row(y)
            .chunk_by(|left, right| (*left == color) == (*right == color))
        {
            if run[0] == color {
                runs.push(Rect::new(x, y, run.len() as i32, 1));
            }
            x += run.len() as i32;
        }
        let is_same = open.len() == runs.len()
            && open
                .iter()
                .zip(&runs)
                .all(|(last, run)| last.left == run.left && last.right == run.right);
        if is_same {
            open.iter_mut().for_each(|area| area.bottom += 1);
        } else {
            done.append(&mut open);
            open = runs;
        }
    }
    done.append(&mut open);
    done
}

fn set_font(call: &Call, change: impl FnOnce(&ScriptFont, &Value) -> Result<()>) -> Result<Value> {
    change(&*call.native::<ScriptFont>()?, call.arg(0))?;
    Ok(Value::Void)
}

fn font_class() -> Object {
    ClassBuilder::new("Font", |object| object.attach(Rc::new(ScriptFont::default())))
        .constructor(|call| {
            let this = call.native::<ScriptFont>()?;
            this.face.replace(call.get(0)?);
            this.size.set(call.get(1)?);
            this.style.set(call.get_or(2, 0)?);
            Ok(Value::Void)
        })
        .property(
            "familyName",
            |call| Ok(call.native::<ScriptFont>()?.face.borrow().as_str().into()),
            |call| {
                set_font(call, |font, value| {
                    ok_after!(drop(font.face.replace(value.string()?.to_string())))
                })
            },
        )
        .property(
            "emSize",
            |call| Ok(call.native::<ScriptFont>()?.size.get().into()),
            |call| set_font(call, |font, value| ok_after!(font.size.set(value.real()?))),
        )
        .property(
            "style",
            |call| Ok(call.native::<ScriptFont>()?.style.get().into()),
            |call| set_font(call, |font, value| ok_after!(font.style.set(value.int()? as i32))),
        )
        .property("forceSelfPathDraw", |_| Ok(false.into()), |_| Ok(Value::Void))
        .getter("ascent", |call| {
            let font = engine().fonts.open(&call.native::<ScriptFont>()?.spec());
            Ok(font.line_ascent().into())
        })
        .getter("descent", |call| {
            let this = call.native::<ScriptFont>()?;
            Ok((this.size.get() - f64::from(engine().fonts.open(&this.spec()).line_ascent())).into())
        })
        .getter("lineSpacing", |call| {
            Ok((call.native::<ScriptFont>()?.size.get() * 1.2).into())
        })
        .build()
}

fn appearance_class() -> Object {
    fn add(call: &Call, pen: Option<Pen>, offset: usize) -> Result<Value> {
        let offset = (
            call.get_or(offset, 0.0)? as f32,
            call.get_or(offset + 1, 0.0)? as f32,
        );
        let paint = Paint {
            brush: Brush::new(call.arg(0))?,
            pen,
            offset,
        };
        call.native::<Appearance>()?.0.borrow_mut().push(paint);
        Ok(Value::Void)
    }
    ClassBuilder::new("Appearance", |object| {
        object.attach(Rc::new(Appearance::default()))
    })
    .constructor(|_| Ok(Value::Void))
    .method("clear", |call| {
        call.native::<Appearance>()?.0.borrow_mut().clear();
        Ok(Value::Void)
    })
    .method("addBrush", |call| add(call, None, 1))
    .method("addPen", |call| add(call, Some(Pen::new(call.arg(1))?), 2))
    .build()
}

/// `PixelFormat32bppARGB`
const PIXEL_FORMAT: i64 = 0x0026_200a;
/// `PixelFormat32bppRGB`
const OPAQUE_PIXEL_FORMAT: i64 = 0x0002_2009;
/// 拡大縮小できること、不透明度と解像度を持つことなどの印。
const EMF_FLAGS: i64 = 0x5_0003;
/// GDI+ が、その処理をできないときに返す値。
const NOT_IMPLEMENTED: i64 = 6;

fn new_image(picture: Option<Picture>) -> Result<Value> {
    let made = krkrz_tjs2::global()
        .get("GdiPlus")?
        .object()?
        .get("Image")?
        .object()?
        .create(&[])?;
    if let Some(native) = made.object()?.native::<ScriptImage>() {
        native.0.replace(picture);
    }
    Ok(made)
}

/// 右に 90 度単位で回し、4 以上なら左右を入れ替える。
fn rotated(image: &Bitmap, kind: i64) -> Bitmap {
    let (width, height) = (image.width(), image.height());
    let is_sideways = kind & 1 != 0;
    let mut result = if is_sideways {
        Bitmap::new(height, width, 0)
    } else {
        Bitmap::new(width, height, 0)
    };
    let own_width = result.width();
    for y in 0..result.height() {
        for x in 0..own_width {
            let turned = if kind & 4 != 0 { own_width - 1 - x } else { x };
            let from = match kind & 3 {
                1 => (y, height - 1 - turned),
                2 => (width - 1 - turned, height - 1 - y),
                3 => (width - 1 - y, turned),
                _ => (turned, y),
            };
            result.set(x, y, image.get(from.0, from.1).unwrap_or(0));
        }
    }
    result
}

fn image_class() -> Object {
    fn load(call: &Call) -> Result<Value> {
        let picture = picture_of(call.arg(0))?;
        call.native::<ScriptImage>()?.0.replace(Some(picture));
        Ok(Value::Void)
    }
    fn picture(call: &Call) -> Result<Option<Picture>> {
        Ok(call.native::<ScriptImage>()?.0.borrow().clone())
    }
    fn bounds(call: &Call) -> Result<[f32; 4]> {
        Ok(picture(call)?.map_or([0.0; 4], |picture| picture.bounds()))
    }
    fn resolution(call: &Call, axis: usize) -> Result<Value> {
        Ok(match picture(call)? {
            Some(Picture::Emf(emf)) => f64::from(emf.resolution[axis]).into(),
            _ => 96.into(),
        })
    }
    /// EMF と、そのほかの画像とで違う値。
    fn either(call: &Call, emf: i64, bitmap: i64) -> Result<Value> {
        let is_emf = matches!(picture(call)?, Some(Picture::Emf(_)));
        Ok(if is_emf { emf } else { bitmap }.into())
    }
    ClassBuilder::new("Image", |object| object.attach(Rc::new(ScriptImage::default())))
        .constructor(|call| {
            if call.arg(0).is_void() {
                Ok(Value::Void)
            } else {
                load(call)
            }
        })
        .method("load", load)
        .method("GetWidth", |call| Ok((bounds(call)?[2].round() as i32).into()))
        .method("GetHeight", |call| Ok((bounds(call)?[3].round() as i32).into()))
        .method("GetHorizontalResolution", |call| resolution(call, 0))
        .method("GetVerticalResolution", |call| resolution(call, 1))
        .method("GetType", |call| either(call, 2, 1))
        .method("GetBounds", |call| new_area("RectF", &bounds(call)?))
        .method("Clone", |call| new_image(picture(call)?))
        .method("GetFlags", |call| either(call, EMF_FLAGS, 0))
        .method("GetLastStatus", |_| Ok(0.into()))
        .method("GetPixelFormat", |call| {
            either(call, OPAQUE_PIXEL_FORMAT, PIXEL_FORMAT)
        })
        .method("RotateFlip", |call| {
            let this = call.native::<ScriptImage>()?;
            Ok(match this.0.borrow_mut().as_mut() {
                Some(Picture::Bitmap(image)) => {
                    *image = rotated(image, call.get(0)?);
                    0.into()
                }
                Some(Picture::Emf(_)) => NOT_IMPLEMENTED.into(),
                None => 0.into(),
            })
        })
        .build()
}

fn path_class() -> Object {
    let class = ClassBuilder::new("Path", |object| object.attach(Rc::new(ScriptPath::default())))
        .constructor(|_| Ok(Value::Void))
        .method("startFigure", |_| Ok(Value::Void))
        .method("closeFigure", |call| {
            call.native::<ScriptPath>()?.0.borrow_mut().close();
            Ok(Value::Void)
        })
        .build();
    for name in SHAPES {
        let draw = Object::closure(move |call| {
            add_shape(name, call, 0, &mut call.native::<ScriptPath>()?.0.borrow_mut())?;
            Ok(Value::Void)
        });
        class.define(name, Value::bound(draw, None));
    }
    class
}

pub fn register(global: &Object) -> Result<()> {
    super::run_script(include_str!("../../scripts/gdi_plus.tjs"), "gdi_plus.tjs")?;
    let gdi_plus = global.get("GdiPlus")?;
    let gdi_plus = gdi_plus.object()?;
    gdi_plus.define("Font", font_class().into());
    gdi_plus.define("Appearance", appearance_class().into());
    gdi_plus.define("Image", image_class().into());
    gdi_plus.define("Path", path_class().into());
    let fonts = Object::function(|_| {
        Ok(Object::array(engine().fonts.names().into_iter().map(Value::from).collect()).into())
    });
    gdi_plus.define("getFontList", fonts.into());
    gdi_plus.define("addPrivateFont", Object::function(add_font).into());
    register_layer(global);
    Ok(())
}

/// アーカイブの中のフォントを使えるようにし、増えた数を返す。
fn add_font(call: &Call) -> Result<Value> {
    call.require(1)?;
    let engine = engine();
    let name = call.get::<String>(0)?;
    let Some(found) = engine.storage.borrow_mut().find(&name) else {
        return Ok(Value::Void);
    };
    let Ok(mut file) = engine.storage.borrow_mut().open(&found) else {
        return Ok(Value::Void);
    };
    let load = move || crate::engine::engine().storage.borrow_mut().read(&found);
    let added = engine
        .fonts
        .add(crate::storage::file_name(&name), &mut *file, Box::new(load));
    Ok(added.map_or(Value::Void, |names| (names.len() as i64).into()))
}

pub fn register_fonts(global: &Object) {
    ClassBuilder::extend(global, "System").static_method("addFont", add_font);
}
