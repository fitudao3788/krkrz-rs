//! スクリプトに公開する `Layer` クラス。

use std::rc::Rc;

use krkrz_graphics::{Rect, filter::Gamma};
use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Value};

use super::{
    DrawFace, Layer, LayerType, Plane,
    drawing::{area, layer, script_glyph, source},
    not_drawable,
};
use crate::{
    engine::engine,
    font::TextStyle,
    image_file,
    images::NO_COLOR_KEY,
    native::{
        bitmap::ScriptBitmap, font::ScriptFont, layer_tree_owner::BitmapLayerTreeOwner, rect::new_rect,
        window::Window,
    },
};

fn this(call: &Call) -> Result<Rc<Layer>> {
    call.native()
}

/// 画素の番地。DLL に渡すためのもので、DLL を使っていなければ 0。
fn pixel_address(call: &Call, plane: Plane, for_write: bool) -> Result<Value> {
    let this = this(call)?;
    let lender = engine().pixel_lender.borrow().clone();
    let address = lender
        .map(|lender| lender.lend(&this, plane, for_write))
        .transpose()?;
    Ok(address.map_or(0, i64::from).into())
}

fn done(result: Result<()>) -> Result<Value> {
    result.map(|()| Value::Void)
}

fn optional(layer: Option<Rc<Layer>>) -> Value {
    layer.map_or(Value::from(None), |layer| layer.owner_value())
}

fn construct(call: &Call) -> Result<Value> {
    call.require(2)?;
    let this = this(call)?;
    this.action.construct(call.this()?, call.arg(0), None)?;
    if call.arg(1).as_object().is_some() {
        let parent = layer(call.arg(1))?;
        this.manager.replace(parent.manager());
        this.join(&parent)?;
        return Ok(Value::Void);
    }
    let owner = call.arg(0).as_object();
    let window = owner.and_then(Object::native::<Window>);
    let bitmap_owner = owner.and_then(Object::native::<BitmapLayerTreeOwner>);
    let manager = match (&window, &bitmap_owner) {
        (Some(window), _) => window.add_manager(),
        (_, Some(bitmap_owner)) => bitmap_owner.add_manager()?,
        _ => return Err(Error::message("Window クラスのオブジェクトを指定してください")),
    };
    this.manager.replace(Some(manager.clone()));
    this.kind.set(LayerType::OPAQUE);
    this.neutral_color.set(0xffff_ffff);
    this.hit_threshold.set(0);
    manager.attach_primary(&this);
    Ok(Value::Void)
}

fn load_images(call: &Call) -> Result<Value> {
    call.require(1)?;
    let this = this(call)?;
    let name = call.get::<String>(0)?;
    if this.image.bounds().is_none() {
        return Err(not_drawable());
    }
    let color_key = call.get_or::<i64>(1, i64::from(NO_COLOR_KEY))? as u32;
    let engine = engine();
    let loaded = engine.images.load(&name, color_key)?;
    let province = loaded
        .province
        .as_ref()
        .map(|name| engine.images.load_province(name))
        .transpose()?;
    this.show_loaded(loaded.clone(), province)?;
    let tags = Object::dictionary();
    for (name, value) in &loaded.tags {
        tags.define(name, value.as_str().into());
    }
    Ok(tags.into())
}

/// `index` から続く、文字の描き方の引数。`skipped` は、間にはさまる別の引数の番号。
pub fn text_style(call: &Call, index: usize, skipped: Option<usize>) -> Result<TextStyle> {
    let at = |offset: usize| {
        index + offset + usize::from(skipped.is_some_and(|skipped| index + offset >= skipped))
    };
    Ok(TextStyle {
        color: call.get::<i64>(at(0))? as u32,
        opacity: call.get_or(at(1), 255)?,
        is_smooth: call.get_or(at(2), true)?,
        shadow_level: call.get_or(at(3), 0)?,
        shadow_color: call.get_or::<i64>(at(4), 0)? as u32,
        shadow_width: call.get_or(at(5), 0)?,
        shadow_offset: (call.get_or(at(6), 0)?, call.get_or(at(7), 0)?),
    })
}

fn draw_text(call: &Call) -> Result<Value> {
    call.require(4)?;
    let this = this(call)?;
    let text = call.arg(2).string()?;
    let style = text_style(call, 3, None)?;
    let surface = this.draw_surface()?;
    let font = engine().fonts.open(&this.font.borrow().borrow());
    let position = (call.get(0)?, call.get(1)?);
    done(this.edit_image(|image, clip| font.draw_text(image, clip, position, text.units(), &style, surface)))
}

fn draw_glyph(call: &Call) -> Result<Value> {
    call.require(4)?;
    done(this(call)?.draw_glyph(
        (call.get(0)?, call.get(1)?),
        &script_glyph(call.arg(2))?,
        &text_style(call, 3, None)?,
    ))
}

/// 1 つの色についての 3 つの引数。
pub fn gamma(call: &Call, index: usize) -> Result<Gamma> {
    Ok(Gamma {
        gamma: call.get_or::<f64>(index, 1.0)? as _,
        floor: call.get_or(index + 1, 0)?,
        ceiling: call.get_or(index + 2, 255)?,
    })
}

fn adjust_gamma(call: &Call) -> Result<Value> {
    if call.args.is_empty() {
        return Ok(Value::Void);
    }
    let gammas = [gamma(call, 0)?, gamma(call, 3)?, gamma(call, 6)?];
    let this = this(call)?;
    let is_premultiplied = this.draw_face() == DrawFace::AddAlpha;
    done(this.edit_image(|image, clip| {
        image.adjust_gamma(clip, gammas, is_premultiplied);
        clip
    }))
}

fn start_transition(call: &Call) -> Result<Value> {
    call.require(1)?;
    let source = call
        .given(2)
        .filter(|value| value.as_object().is_some())
        .map(layer)
        .transpose()?;
    done(this(call)?.start_transition(
        &call.get::<String>(0)?,
        call.get_or(1, true)?,
        source,
        call.arg(3).clone(),
    ))
}

fn font_object(call: &Call) -> Result<Value> {
    let this = this(call)?;
    if let Some(font) = &*this.font_object.borrow() {
        return Ok(font.clone().into());
    }
    let class = krkrz_tjs2::global().get("Font")?;
    let Value::Object(Some(object), _) = class.object()?.create(&[])? else {
        return Err(Error::InvalidObject);
    };
    if let Some(font) = object.native::<ScriptFont>() {
        font.share(this.font.borrow().clone());
    }
    this.font_object.replace(Some(object.clone()));
    Ok(object.into())
}

fn face_number(face: Option<DrawFace>) -> i64 {
    match face {
        None => 128,
        Some(DrawFace::Alpha) => 0,
        Some(DrawFace::Opaque) => 1,
        Some(DrawFace::Mask) => 2,
        Some(DrawFace::Province) => 3,
        Some(DrawFace::AddAlpha) => 4,
    }
}

pub fn face_from_number(number: i64) -> Option<DrawFace> {
    match number {
        0 => Some(DrawFace::Alpha),
        1 => Some(DrawFace::Opaque),
        2 => Some(DrawFace::Mask),
        3 => Some(DrawFace::Province),
        4 => Some(DrawFace::AddAlpha),
        _ => None,
    }
}

fn set_face(call: &Call) -> Result<Value> {
    this(call)?.face.set(face_from_number(call.get(0)?));
    Ok(Value::Void)
}

fn set_parent(call: &Call) -> Result<Value> {
    let this = this(call)?;
    if call.arg(0).as_object().is_none() {
        this.part();
        return Ok(Value::Void);
    }
    done(this.join(&layer(call.arg(0))?))
}

/// 出来事を、作るときに渡された持ち主の `action` に知らせる関数。
macro_rules! events {
    ($builder:expr, { $($event:literal($($member:literal),*)),* $(,)? }) => {
        $builder$(.method($event, |call| {
            let names: &[&str] = &[$($member),*];
            let members: Vec<_> = names.iter().enumerate().map(|(index, name)| (*name, call.arg(index).clone())).collect();
            this(call)?.action.invoke(call.this()?, $event, &members)
        }))*
    };
}

/// 決まった手順で読み書きするプロパティ。
macro_rules! properties {
    ($builder:expr, { $($name:literal => $get:expr, $set:expr;)* }) => {
        $builder$(.property(
            $name,
            |call| {
                let get: fn(&Rc<Layer>) -> Value = $get;
                Ok(get(&this(call)?))
            },
            |call| {
                let set: fn(&Rc<Layer>, &Call) -> Result<()> = $set;
                done(set(&this(call)?, call))
            },
        ))*
    };
}

pub fn register(global: &Object) {
    let builder = ClassBuilder::new("Layer", |object| object.attach(Layer::new())).constructor(construct);
    let parts = [
        tree_methods,
        image_methods,
        geometry_methods,
        drawing_methods,
        control_methods,
        members,
        pointer_events,
        keyboard_events,
        properties,
    ];
    parts
        .into_iter()
        .fold(builder, |builder, add| add(builder))
        .register(global);
}

/// 重なりの順番を変える。
fn tree_methods(builder: ClassBuilder) -> ClassBuilder {
    builder
        .method("moveBefore", |call| {
            done(this(call)?.move_next_to(&*layer(call.arg(0))?, true))
        })
        .method("moveBehind", |call| {
            done(this(call)?.move_next_to(&*layer(call.arg(0))?, false))
        })
        .method("bringToFront", |call| done(this(call)?.set_order(i32::MAX)))
        .method("bringToBack", |call| done(this(call)?.set_order(0)))
}

/// 画像の読み書きと画素。
fn image_methods(builder: ClassBuilder) -> ClassBuilder {
    builder
        .method("saveLayerImage", |call| {
            call.require(1)?;
            image_file::save(&this(call)?.image().ok_or_else(not_drawable)?, call)
        })
        .method("loadImages", load_images)
        .method("loadProvinceImage", |call| {
            let this = this(call)?;
            let province = engine().images.load_province(&call.get::<String>(0)?)?;
            let bounds = this.image.bounds().ok_or_else(not_drawable)?;
            if province.bounds() != bounds {
                return Err(Error::message("領域画像の大きさが、元の画像と違います"));
            }
            this.province.replace(Some(province));
            this.image_modified.set(true);
            Ok(Value::Void)
        })
        .method("getMainPixel", |call| {
            Ok((this(call)?.pixel(call.get(0)?, call.get(1)?)? & 0x00ff_ffff).into())
        })
        .method("setMainPixel", |call| {
            let color = call.get::<i64>(2)? as u32 & 0x00ff_ffff;
            done(this(call)?.set_pixel(call.get(0)?, call.get(1)?, |pixel| pixel & 0xff00_0000 | color))
        })
        .method("getMaskPixel", |call| {
            Ok((this(call)?.pixel(call.get(0)?, call.get(1)?)? >> 24).into())
        })
        .method("setMaskPixel", |call| {
            let alpha = (call.get::<i64>(2)? as u32 & 0xff) << 24;
            done(this(call)?.set_pixel(call.get(0)?, call.get(1)?, |pixel| pixel & 0x00ff_ffff | alpha))
        })
        .method("getProvincePixel", |call| {
            let (x, y) = (call.get(0)?, call.get(1)?);
            let province = this(call)?.province();
            Ok(province
                .and_then(|province| province.get(x, y))
                .unwrap_or(0)
                .into())
        })
        .method("setProvincePixel", |call| {
            let (x, y, value) = (call.get(0)?, call.get(1)?, call.get::<i64>(2)? as u8);
            done(this(call)?.edit_province(|province, clip| {
                if clip.contains(x, y) {
                    province.set(x, y, value);
                }
            }))
        })
}

/// 位置と大きさ。
fn geometry_methods(builder: ClassBuilder) -> ClassBuilder {
    builder
        .method("getLayerAt", |call| {
            call.require(2)?;
            let this = this(call)?;
            let except = call.arg(2).truthy().then_some(&*this);
            let Some(manager) = this.manager() else {
                return Ok(Value::from(None));
            };
            let (left, top) = this.offset_from_primary();
            let found = manager.layer_at(
                call.get::<i32>(0)? + left,
                call.get::<i32>(1)? + top,
                except,
                call.arg(3).truthy(),
            )?;
            Ok(optional(found))
        })
        .method("setPos", |call| {
            let this = this(call)?;
            this.set_position(call.get(0)?, call.get(1)?)?;
            if call.given(2).is_some() && call.given(3).is_some() {
                this.set_size(call.get(2)?, call.get(3)?)?;
            }
            Ok(Value::Void)
        })
        .method("setSize", |call| {
            done(this(call)?.set_size(call.get(0)?, call.get(1)?))
        })
        .method("setSizeToImageSize", |call| {
            let this = this(call)?;
            let image = this.image.bounds().ok_or_else(not_drawable)?;
            done(this.set_size(image.width(), image.height()))
        })
        .method("setImagePos", |call| {
            done(this(call)?.set_image_position(call.get(0)?, call.get(1)?))
        })
        .method("setImageSize", |call| {
            done(this(call)?.set_image_size(call.get(0)?, call.get(1)?))
        })
        // 画像は書き換えるときに複製されるため、共有を断つ操作は要らない。
        .method("independMainImage", |_| Ok(Value::Void))
        .method("independProvinceImage", |_| Ok(Value::Void))
}

/// 描画。
fn drawing_methods(builder: ClassBuilder) -> ClassBuilder {
    builder
        .method("setClip", |call| {
            let this = this(call)?;
            if call.args.is_empty() {
                this.reset_clip();
            } else {
                this.set_clip(area(call, 0)?);
            }
            Ok(Value::Void)
        })
        .method("fillRect", |call| {
            done(this(call)?.fill_rect(area(call, 0)?, call.get::<i64>(4)? as u32))
        })
        .method("colorRect", |call| {
            done(this(call)?.color_rect(area(call, 0)?, call.get::<i64>(4)? as u32, call.get_or(5, 255)?))
        })
        .method("drawText", draw_text)
        .method("drawGlyph", draw_glyph)
        .method("piledCopy", |call| {
            done(this(call)?.piled_copy(call.get(0)?, call.get(1)?, &*layer(call.arg(2))?, area(call, 3)?))
        })
        .method("copyRect", |call| done(this(call)?.copy_rect(call)))
        .method("copy9Patch", |call| {
            let margin = this(call)?.copy_nine_patch(&source(call.arg(0))?.image)?;
            margin.map_or(Ok(Value::Void), new_rect)
        })
        .method("operateRect", |call| done(this(call)?.operate_rect(call)))
        .method("stretchCopy", |call| done(this(call)?.stretch_copy(call)))
        .method("operateStretch", |call| done(this(call)?.operate_stretch(call)))
        .method("affineCopy", |call| done(this(call)?.affine_copy(call)))
        .method("operateAffine", |call| done(this(call)?.operate_affine(call)))
        .method("doBoxBlur", |call| {
            let this = this(call)?;
            let (x, y) = (call.get_or(0, 1)?, call.get_or(1, 1)?);
            let with_alpha = this.draw_face() == DrawFace::Alpha;
            done(this.edit_image(|image, clip| {
                image.box_blur(clip, x, y, with_alpha);
                clip
            }))
        })
        .method("adjustGamma", adjust_gamma)
        .method("doGrayScale", |call| {
            done(this(call)?.edit_image(|image, clip| {
                image.gray_scale(clip);
                clip
            }))
        })
        .method("flipLR", |call| {
            let this = this(call)?;
            if let Some(province) = this.province.borrow_mut().as_mut() {
                province.flip_horizontal(province.bounds());
            }
            done(this.edit_image(|image, _| {
                image.flip_horizontal(image.bounds());
                image.bounds()
            }))
        })
        .method("flipUD", |call| {
            let this = this(call)?;
            if let Some(province) = this.province.borrow_mut().as_mut() {
                province.flip_vertical(province.bounds());
            }
            done(this.edit_image(|image, _| {
                image.flip_vertical(image.bounds());
                image.bounds()
            }))
        })
        .method("convertType", |call| done(this(call)?.convert_type(call.get(0)?)))
}

/// 再描画、フォーカス、トランジションなど。
fn control_methods(builder: ClassBuilder) -> ClassBuilder {
    builder
        .method("update", |call| {
            let this = this(call)?;
            this.calls_paint.set(true);
            this.update(if call.args.is_empty() {
                this.bounds()
            } else {
                area(call, 0)?
            });
            Ok(Value::Void)
        })
        .method("setCursorPos", |call| {
            let this = this(call)?;
            let (left, top) = this.offset_from_primary();
            if let Some(tree_owner) = this.manager().and_then(|manager| manager.tree_owner()) {
                tree_owner.set_cursor_position(call.get::<i32>(0)? + left, call.get::<i32>(1)? + top);
            }
            Ok(Value::Void)
        })
        .method("releaseCapture", |call| {
            this(call)?.manager().inspect(|manager| manager.release_capture());
            Ok(Value::Void)
        })
        .method("releaseTouchCapture", |call| {
            let id = call.given(0).map(Value::int).transpose()?;
            this(call)?.manager().inspect(|manager| manager.release_touch(id));
            Ok(Value::Void)
        })
        .method("focus", |call| {
            let this = this(call)?;
            let direction = call.args.is_empty() || call.arg(0).truthy();
            let Some(manager) = this.manager() else {
                return Ok(false.into());
            };
            Ok(manager.set_focus(Some(this), direction)?.into())
        })
        .method("focusPrev", |call| {
            let manager = this(call)?.manager();
            Ok(optional(
                manager.map_or(Ok(None), |manager| manager.focus_neighbor(false))?,
            ))
        })
        .method("focusNext", |call| {
            let manager = this(call)?.manager();
            Ok(optional(
                manager.map_or(Ok(None), |manager| manager.focus_neighbor(true))?,
            ))
        })
        .method("setMode", |call| {
            let this = this(call)?;
            done(this.manager().map_or(Ok(()), |manager| manager.add_modal(&this)))
        })
        .method("removeMode", |call| {
            let this = this(call)?;
            done(this.manager().map_or(Ok(()), |manager| {
                manager.remove_modal(|layer| layer.is_same(&this))
            }))
        })
        .method("setAttentionPos", |call| {
            this(call)?.attention.set((call.get(0)?, call.get(1)?));
            Ok(Value::Void)
        })
        .method("beginTransition", start_transition)
        .method("stopTransition", |call| done(this(call)?.stop_transition()))
        .method("assignImages", |call| {
            done(this(call)?.assign_images(&*layer(call.arg(0))?))
        })
        .method("dump", |call| {
            let mut lines = String::new();
            this(call)?.describe(0, &mut lines);
            lines.lines().for_each(|line| engine().log(line));
            Ok(Value::Void)
        })
        .method("copyToBitmapFromMainImage", |call| {
            let bitmap = call
                .arg(0)
                .as_object()
                .and_then(Object::native::<ScriptBitmap>)
                .ok_or(Error::InvalidObject)?;
            bitmap.replace(this(call)?.image().ok_or_else(not_drawable)?);
            Ok(Value::Void)
        })
        .method("copyFromBitmapToMainImage", |call| {
            let bitmap = call
                .arg(0)
                .as_object()
                .and_then(Object::native::<ScriptBitmap>)
                .ok_or(Error::InvalidObject)?;
            done(this(call)?.replace_image(Some(bitmap.image()), None))
        })
        .method("onHitTest", |call| {
            this(call)?.hit_result.set(call.arg(2).truthy());
            Ok(Value::Void)
        })
}

/// 値を持つメンバー。
fn members(builder: ClassBuilder) -> ClassBuilder {
    builder
        .getter("children", |call| {
            Ok(Object::array(
                this(call)?
                    .children()
                    .iter()
                    .map(|child| child.owner_value())
                    .collect(),
            )
            .into())
        })
        .property("parent", |call| Ok(optional(this(call)?.parent())), set_parent)
        .getter("nodeVisible", |call| Ok(this(call)?.is_node_visible().into()))
        .getter("nodeEnabled", |call| Ok(this(call)?.is_node_enabled().into()))
        .getter("nodeFocusable", |call| Ok(this(call)?.is_node_focusable().into()))
        .getter("prevFocusable", |call| {
            Ok(optional(this(call)?.previous_focusable()?))
        })
        .getter("nextFocusable", |call| {
            Ok(optional(this(call)?.next_focusable()?))
        })
        .getter("focused", |call| {
            let this = this(call)?;
            Ok(this
                .manager()
                .and_then(|manager| manager.focused())
                .is_some_and(|focused| this.is_same(&focused))
                .into())
        })
        .getter("window", |call| {
            let window = this(call)?.manager().and_then(|manager| manager.tree_owner());
            Ok(window.and_then(|window| window.owner()).into())
        })
        .getter("isPrimary", |call| Ok(this(call)?.is_primary().into()))
        .getter("mainImageBuffer", |call| pixel_address(call, Plane::Main, false))
        .getter("mainImageBufferForWrite", |call| {
            pixel_address(call, Plane::Main, true)
        })
        .getter("mainImageBufferPitch", |call| {
            Ok((this(call)?.image_size().0 * 4).into())
        })
        .getter("provinceImageBuffer", |call| {
            pixel_address(call, Plane::Province, false)
        })
        .getter("provinceImageBufferForWrite", |call| {
            pixel_address(call, Plane::Province, true)
        })
        .getter("provinceImageBufferPitch", |call| {
            Ok(this(call)?.image_size().0.into())
        })
        .getter("font", font_object)
        .property(
            "face",
            |call| Ok(face_number(this(call)?.face.get()).into()),
            set_face,
        )
}

/// 操作を `action` に伝えるイベント。
fn pointer_events(builder: ClassBuilder) -> ClassBuilder {
    events!(builder, {
        "onClick"("x", "y"),
        "onDoubleClick"("x", "y"),
        "onMouseDown"("x", "y", "button", "shift"),
        "onMouseUp"("x", "y", "button", "shift"),
        "onMouseMove"("x", "y", "shift"),
        "onMouseEnter"(),
        "onMouseLeave"(),
        "onMouseWheel"("shift", "delta", "x", "y"),
        "onTouchDown"("x", "y", "cx", "cy", "id"),
        "onTouchUp"("x", "y", "cx", "cy", "id"),
        "onTouchMove"("x", "y", "cx", "cy", "id"),
        "onTouchScaling"("startdistance", "currentdistance", "cx", "cy", "flag"),
        "onTouchRotate"("startangle", "currentangle", "distance", "cx", "cy", "flag"),
        "onMultiTouch"(),
        "onBlur"("focused"),
        "onFocus"("blurred", "direction"),
        "onNodeEnabled"(),
        "onNodeDisabled"(),
        "onPaint"(),
        "onTransitionCompleted"("dest", "src"),
    })
}

/// キーの操作と、フォーカスの移動先の問い合わせ。
fn keyboard_events(builder: ClassBuilder) -> ClassBuilder {
    builder
        .method("onKeyDown", |call| {
            let this = this(call)?;
            let members = [
                ("key", call.arg(0).clone()),
                ("shift", call.arg(1).clone()),
                ("process", call.arg(2).clone()),
            ];
            this.action.invoke(call.this()?, "onKeyDown", &members)?;
            if call.args.len() < 3 || call.arg(2).truthy() {
                this.default_key_down(call.get(0)?, call.get(1)?)?;
            }
            Ok(Value::Void)
        })
        .method("onKeyUp", |call| {
            let this = this(call)?;
            let members = [
                ("key", call.arg(0).clone()),
                ("shift", call.arg(1).clone()),
                ("process", call.arg(2).clone()),
            ];
            this.action.invoke(call.this()?, "onKeyUp", &members)?;
            if call.args.len() < 3 || call.arg(2).truthy() {
                this.default_key_up(call.get(0)?, call.get(1)?)?;
            }
            Ok(Value::Void)
        })
        .method("onKeyPress", |call| {
            let this = this(call)?;
            this.action.invoke(
                call.this()?,
                "onKeyPress",
                &[("key", call.arg(0).clone()), ("process", call.arg(1).clone())],
            )?;
            if call.args.len() < 2 || call.arg(1).truthy() {
                this.default_key_press(&call.get::<String>(0)?)?;
            }
            Ok(Value::Void)
        })
        .method("onSearchPrevFocusable", choose_focus)
        .method("onSearchNextFocusable", choose_focus)
        .method("onBeforeFocus", choose_focus)
}

/// 読み書きできるプロパティ。
fn properties(builder: ClassBuilder) -> ClassBuilder {
    properties!(builder, {
        "order" => |this| this.order().into(), |this, call| this.set_order(call.get(0)?);
        "absolute" => |this| this.absolute_order().into(), |this, call| this.set_absolute_order(call.get(0)?);
        "absoluteOrderMode" => |this| this.absolute_order_mode.get().into(), |this, call| {
            this.set_absolute_order_mode(call.get(0)?);
            Ok(())
        };
        "visible" => |this| this.visible.get().into(), |this, call| this.set_visible(call.get(0)?);
        "opacity" => |this| this.opacity.get().into(), |this, call| this.set_opacity(call.get(0)?);
        "cached" => |this| this.is_cached.get().into(), |this, call| ok_after!(this.is_cached.set(call.get(0)?));
        "left" => |this| this.left.get().into(), |this, call| this.set_position(call.get(0)?, this.top.get());
        "top" => |this| this.top.get().into(), |this, call| this.set_position(this.left.get(), call.get(0)?);
        "width" => |this| this.width.get().into(), |this, call| this.set_size(call.get(0)?, this.height.get());
        "height" => |this| this.height.get().into(), |this, call| this.set_size(this.width.get(), call.get(0)?);
        "imageLeft" => |this| this.image_left.get().into(), |this, call| this.set_image_position(call.get(0)?, this.image_top.get());
        "imageTop" => |this| this.image_top.get().into(), |this, call| this.set_image_position(this.image_left.get(), call.get(0)?);
        "imageWidth" => |this| this.image_size().0.into(), |this, call| this.set_image_size(call.get(0)?, this.image_size().1);
        "imageHeight" => |this| this.image_size().1.into(), |this, call| this.set_image_size(this.image_size().0, call.get(0)?);
        "type" => |this| this.kind.get().0.into(), |this, call| ok_after!(this.set_kind(LayerType(call.get(0)?)));
        "holdAlpha" => |this| this.hold_alpha.get().into(), |this, call| ok_after!(this.hold_alpha.set(call.get(0)?));
        "clipLeft" => |this| this.clip.get().left.into(), |this, call| {
            let clip = this.clip.get();
            ok_after!(this.set_clip(Rect::new(call.get(0)?, clip.top, clip.width(), clip.height())))
        };
        "clipTop" => |this| this.clip.get().top.into(), |this, call| {
            let clip = this.clip.get();
            ok_after!(this.set_clip(Rect::new(clip.left, call.get(0)?, clip.width(), clip.height())))
        };
        "clipWidth" => |this| this.clip.get().width().into(), |this, call| {
            let clip = this.clip.get();
            ok_after!(this.set_clip(Rect::new(clip.left, clip.top, call.get(0)?, clip.height())))
        };
        "clipHeight" => |this| this.clip.get().height().into(), |this, call| {
            let clip = this.clip.get();
            ok_after!(this.set_clip(Rect::new(clip.left, clip.top, clip.width(), call.get(0)?)))
        };
        "imageModified" => |this| this.image_modified.get().into(), |this, call| ok_after!(this.image_modified.set(call.get(0)?));
        "hitType" => |this| i64::from(this.hits_province.get()).into(), |this, call| ok_after!(this.hits_province.set(call.get::<i64>(0)? == 1));
        "hitThreshold" => |this| this.hit_threshold.get().into(), |this, call| ok_after!(this.hit_threshold.set(call.get(0)?));
        "cursor" => |this| this.cursor.get().into(), |this, call| {
            // 独自のカーソルのファイル名は、標準の形にする。
            this.cursor.set(call.get(0).unwrap_or(0));
            this.manager().inspect(|manager| manager.cursor_changed(this));
            Ok(())
        };
        "cursorX" => |this| this.cursor_position().0.into(), |this, call| this.move_cursor(Some(call.get(0)?), None);
        "cursorY" => |this| this.cursor_position().1.into(), |this, call| this.move_cursor(None, Some(call.get(0)?));
        "hint" => |this| this.hint.borrow().as_str().into(), |this, call| {
            this.hint.replace(call.get(0)?);
            this.shows_parent_hint.set(false);
            this.ignores_hint.set(false);
            this.manager().inspect(|manager| manager.hint_changed(this));
            Ok(())
        };
        "showParentHint" => |this| this.shows_parent_hint.get().into(), |this, call| ok_after!(this.shows_parent_hint.set(call.get(0)?));
        "ignoreHintSensing" => |this| this.ignores_hint.get().into(), |this, call| ok_after!(this.ignores_hint.set(call.get(0)?));
        "focusable" => |this| this.focusable.get().into(), |this, call| this.set_focusable(call.get(0)?);
        "joinFocusChain" => |this| this.joins_focus_chain.get().into(), |this, call| ok_after!(this.joins_focus_chain.set(call.get(0)?));
        "enabled" => |this| this.enabled.get().into(), |this, call| this.set_enabled(call.get(0)?);
        "attentionLeft" => |this| this.attention.get().0.into(), |this, call| ok_after!(this.attention.set((call.get(0)?, this.attention.get().1)));
        "attentionTop" => |this| this.attention.get().1.into(), |this, call| ok_after!(this.attention.set((this.attention.get().0, call.get(0)?)));
        "useAttention" => |this| this.uses_attention.get().into(), |this, call| ok_after!(this.uses_attention.set(call.get(0)?));
        "imeMode" => |this| this.ime_mode.get().into(), |this, call| ok_after!(this.ime_mode.set(call.get(0)?));
        "callOnPaint" => |this| this.calls_paint.get().into(), |this, call| ok_after!(this.calls_paint.set(call.get(0)?));
        "name" => |this| this.name.borrow().as_str().into(), |this, call| {
            this.name.replace(call.get(0)?);
            Ok(())
        };
        "neutralColor" => |this| this.neutral_color.get().into(), |this, call| ok_after!(this.neutral_color.set(call.get::<i64>(0)? as u32));
        "hasImage" => |this| this.image.bounds().is_some().into(), |this, call| {
            if !call.get::<bool>(0)? {
                this.image.replace(None);
                this.province.replace(None);
                this.update_all();
            } else if this.image.bounds().is_none() {
                if !this.kind.get().can_have_image() {
                    return Err(not_drawable());
                }
                this.allocate_image();
            }
            Ok(())
        };
    })
}

fn choose_focus(call: &Call) -> Result<Value> {
    let chosen = call
        .given(0)
        .filter(|value| value.as_object().is_some())
        .map(layer)
        .transpose()?;
    this(call)?.focus_result.replace(chosen);
    Ok(Value::Void)
}

impl Layer {
    fn image_size(&self) -> (i32, i32) {
        let bounds = self.image_bounds();
        (bounds.width(), bounds.height())
    }

    fn cursor_position(&self) -> (i32, i32) {
        let (left, top) = self.offset_from_primary();
        let manager = self.manager();
        let actual = manager
            .as_ref()
            .and_then(|manager| manager.tree_owner()?.cursor_position());
        let (x, y) = actual
            .or_else(|| manager.map(|manager| manager.mouse()))
            .unwrap_or_default();
        (x - left, y - top)
    }

    fn move_cursor(&self, x: Option<i32>, y: Option<i32>) -> Result<()> {
        let (own_x, own_y) = self.cursor_position();
        let (left, top) = self.offset_from_primary();
        if let Some(tree_owner) = self.manager().and_then(|manager| manager.tree_owner()) {
            tree_owner.set_cursor_position(x.unwrap_or(own_x) + left, y.unwrap_or(own_y) + top);
        }
        Ok(())
    }
}
