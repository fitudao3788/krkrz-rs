//! スクリプトから見える `Window` クラス。

use super::*;

fn this(call: &Call) -> Result<Rc<Window>> {
    call.native()
}

fn done(result: Result<()>) -> Result<Value> {
    result.map(|()| Value::Void)
}

fn construct(call: &Call) -> Result<Value> {
    let this = this(call)?;
    let object = call.this()?;
    this.object.replace(object.downgrade());
    engine().windows.add(&this);
    let class = krkrz_tjs2::global()
        .get("Window")?
        .object()?
        .get("BasicDrawDevice")?;
    let device = class.object()?.create(&[])?;
    this.draw_device.replace(device);
    Ok(Value::Void)
}

macro_rules! events {
    ($builder:expr, { $($event:literal($($member:literal),*)),* $(,)? }) => {
        $builder$(.method($event, |call| {
            let names: &[&str] = &[$($member),*];
            let members: Vec<_> = names.iter().enumerate().map(|(index, name)| (*name, call.arg(index).clone())).collect();
            let object = call.this()?;
            match object.call_member(&"action".into(), &[event_object(object, $event, &members)], object) {
                Err(Error::MemberNotFound) => Ok(Value::Void),
                result => result,
            }
        }))*
    };
}

fn set_pair(call: &Call, first: &'static str, second: &'static str) -> Result<Value> {
    let this = this(call)?;
    this.set_number(first, call.get(0)?);
    this.set_number(second, call.get(1)?);
    engine().windows.rearrange();
    Ok(Value::Void)
}

/// `index` から続く引数に、横、縦、全体の速さを入れる。
fn return_velocity(velocity: Option<(f64, f64)>, index: usize) -> bool {
    if let Some((x, y)) = velocity {
        [x, y, x.hypot(y)]
            .into_iter()
            .enumerate()
            .for_each(|(offset, speed)| set_argument(index + offset, speed.into()));
    }
    velocity.is_some()
}

/// 覚えておくだけで、動作には影響しないプロパティ。
macro_rules! inert {
    ($builder:expr, { $($name:literal => $default:expr),* $(,)? }) => {
        $builder$(.property(
            $name,
            |call| Ok(this(call)?.values.borrow().get($name).cloned().unwrap_or_else(|| Value::from($default))),
            |call| {
                let this = this(call)?;
                this.values.borrow_mut().insert($name, call.arg(0).clone());
                this.update_extent();
                engine().windows.rearrange();
                Ok(Value::Void)
            },
        ))*
    };
}

macro_rules! ignored {
    ($builder:expr, [$($name:literal),* $(,)?]) => { $builder$(.method($name, |_| Ok(Value::Void)))* };
}

pub fn register(global: &Object) {
    let draw_device = ClassBuilder::new("BasicDrawDevice", |_| {})
        .constructor(|_| Ok(Value::Void))
        .method("recreate", |_| Ok(Value::Void))
        .getter("interface", |_| Ok(0.into()))
        .build();
    let builder = ClassBuilder::new("Window", |object| object.attach(Window::new()))
        .constructor(construct)
        .constant("BasicDrawDevice", draw_device.clone())
        .constant("PassThroughDrawDevice", draw_device)
        .static_property(
            "mainWindow",
            |_| Ok(engine().windows.main().and_then(|window| window.owner()).into()),
            None,
        );
    let parts = [
        window_methods,
        content_methods,
        value_properties,
        read_only_members,
        size_properties,
        passive_members,
    ];
    parts
        .into_iter()
        .fold(builder, |builder, add| add(builder))
        .register(global);
}

/// 表示、位置、指やマウスの速さ。
fn window_methods(builder: ClassBuilder) -> ClassBuilder {
    builder
        .method("close", |call| done(this(call)?.close()))
        .method("onCloseQuery", |call| {
            this(call)?.can_close.set(call.arg(0).truthy());
            Ok(Value::Void)
        })
        .method("showModal", |call| {
            this(call)?.show_modal();
            Ok(Value::Void)
        })
        .method("update", |_| {
            engine().windows.draw();
            Ok(Value::Void)
        })
        .method("setPos", |call| {
            this(call)?.set_position(call.get(0)?, call.get(1)?);
            Ok(Value::Void)
        })
        .method("setLayerPos", |call| set_pair(call, "layerLeft", "layerTop"))
        .method("setMinSize", |call| set_pair(call, "minWidth", "minHeight"))
        .method("setMaxSize", |call| set_pair(call, "maxWidth", "maxHeight"))
        .method("bringToFront", |call| {
            engine().windows.bring_to_front(&this(call)?);
            Ok(Value::Void)
        })
        .method("beginMove", |call| {
            let this = this(call)?;
            if this.is_main() {
                this.change(WindowChange::BeginMove);
            } else {
                engine()
                    .windows
                    .start_moving(&this, engine().platform.cursor_position());
            }
            Ok(Value::Void)
        })
        .method("getTouchPoint", |call| {
            let this = this(call)?;
            let touches = this.touches.borrow();
            let point = touches.points.get(call.get::<i64>(0)? as usize);
            let point = point.ok_or_else(|| Error::message("触れている指の番号が正しくありません"))?;
            let result = Object::dictionary();
            let (start, position) = (point.start, point.position);
            let members = [
                ("startX", start.0),
                ("startY", start.1),
                ("x", position.0),
                ("y", position.1),
            ];
            members
                .into_iter()
                .for_each(|(name, value)| result.define(name, value.into()));
            result.define("ID", point.id.into());
            Ok(result.into())
        })
        .method("getTouchVelocity", |call| {
            call.require(4)?;
            let velocity = this(call)?.touches.borrow().velocity(call.get(0)?);
            Ok(return_velocity(velocity, 1).into())
        })
        .method("getMouseVelocity", |call| {
            call.require(3)?;
            let velocity = this(call)?.mouse_velocity.borrow().get();
            Ok(return_velocity(velocity, 0).into())
        })
        .method("resetMouseVelocity", |call| {
            this(call)?.mouse_velocity.borrow_mut().clear();
            Ok(Value::Void)
        })
        // 全画面では、いつも画面の解像度のまま表示する。
        .static_method("findFullScreenCandidates", |_| Ok(Value::Void))
        .property(
            "touchScaleThreshold",
            |call| Ok(this(call)?.touches.borrow().scale_threshold.into()),
            |call| {
                this(call)?.touches.borrow_mut().scale_threshold = call.get(0)?;
                Ok(Value::Void)
            },
        )
        .property(
            "touchRotateThreshold",
            |call| Ok(this(call)?.touches.borrow().rotate_threshold.into()),
            |call| {
                this(call)?.touches.borrow_mut().rotate_threshold = call.get(0)?;
                Ok(Value::Void)
            },
        )
}

/// 中に持つもの、大きさ、入力。
fn content_methods(builder: ClassBuilder) -> ClassBuilder {
    builder
        .method("add", |call| {
            let this = this(call)?;
            let mut objects = this.objects.borrow_mut();
            if !objects.iter().any(|known| known.identical(call.arg(0))) {
                objects.push(call.arg(0).clone());
            }
            Ok(Value::Void)
        })
        .method("remove", |call| {
            let this = this(call)?;
            let mut objects = this.objects.borrow_mut();
            let removed = objects
                .iter()
                .position(|known| known.identical(call.arg(0)))
                .map(|index| objects.remove(index));
            drop(objects);
            drop(removed);
            Ok(Value::Void)
        })
        .method("setSize", |call| {
            this(call)?.set_inner_size(call.get(0)?, call.get(1)?);
            Ok(Value::Void)
        })
        .method("setInnerSize", |call| {
            this(call)?.set_inner_size(call.get(0)?, call.get(1)?);
            Ok(Value::Void)
        })
        .method("setZoom", |call| {
            this(call)?.zoom.set((call.get(0)?, call.get(1)?));
            Ok(Value::Void)
        })
        .method("hideMouseCursor", |call| {
            let this = this(call)?;
            if this.cursor_state.get() == 0 {
                this.set_cursor_state(CURSOR_HIDDEN_TEMPORARILY);
            }
            Ok(Value::Void)
        })
        .method("postInputEvent", |call| {
            done(this(call)?.post_input(&call.get::<String>(0)?, call.arg(1)))
        })
}

/// 読み書きできるプロパティ。
fn value_properties(builder: ClassBuilder) -> ClassBuilder {
    builder
        .property(
            "visible",
            |call| Ok(this(call)?.is_visible.get().into()),
            |call| {
                this(call)?.set_visible(call.get(0)?);
                Ok(Value::Void)
            },
        )
        .property(
            "caption",
            |call| Ok(this(call)?.caption.borrow().as_str().into()),
            |call| {
                let this = this(call)?;
                this.caption.replace(call.get(0)?);
                this.change(WindowChange::Title(this.caption.borrow().clone()));
                Ok(Value::Void)
            },
        )
        .property(
            "fullScreen",
            |call| Ok(this(call)?.is_full_screen.get().into()),
            |call| {
                let this = this(call)?;
                this.is_full_screen.set(call.get(0)?);
                this.update_extent();
                Ok(Value::Void)
            },
        )
        .property(
            "_maximized",
            |call| Ok(this(call)?.is_maximized.get().into()),
            |call| {
                let this = this(call)?;
                this.is_maximized.set(call.get(0)?);
                this.update_extent();
                Ok(Value::Void)
            },
        )
        .property(
            "mouseCursorState",
            |call| Ok(this(call)?.cursor_state.get().into()),
            |call| {
                this(call)?.set_cursor_state(call.get::<i64>(0)?.clamp(0, CURSOR_HIDDEN));
                Ok(Value::Void)
            },
        )
        .property(
            "drawDevice",
            |call| Ok(this(call)?.draw_device.borrow().clone()),
            |call| {
                let previous = this(call)?.draw_device.replace(call.arg(0).clone());
                drop(previous);
                Ok(Value::Void)
            },
        )
        .property(
            "focusedLayer",
            |call| {
                let focused = this(call)?
                    .managers()
                    .first()
                    .and_then(|manager| manager.focused());
                Ok(focused.map_or(Value::from(None), |layer| layer.owner_value()))
            },
            |call| {
                let manager = this(call)?.managers().first().cloned();
                if let Some(manager) = manager {
                    let layer = call
                        .arg(0)
                        .as_object()
                        .map(|_| crate::native::layer::layer_of(call.arg(0)))
                        .transpose()?;
                    manager.focus(layer)?;
                }
                Ok(Value::Void)
            },
        )
}

/// 読み取りだけのプロパティ。
fn read_only_members(builder: ClassBuilder) -> ClassBuilder {
    builder
        .getter("primaryLayer", |call| {
            let primary = this(call)?
                .managers()
                .first()
                .and_then(|manager| manager.primary());
            primary
                .map(|layer| layer.owner_value())
                .ok_or_else(|| Error::message("ウィンドウにレイヤーがありません"))
        })
        .getter("layerTreeOwnerInterface", |_| Ok(0.into()))
        .getter("HWND", |_| Ok(0.into()))
        .getter("touchPointCount", |call| {
            Ok(this(call)?.touches.borrow().points.len().into())
        })
        .getter("displayOrientation", |_| {
            Ok(engine().windows.orientation().into())
        })
        .getter("displayRotate", |_| Ok(0.into()))
}

/// 大きさ、拡大率、手前に出すかどうか。
fn size_properties(builder: ClassBuilder) -> ClassBuilder {
    macro_rules! size {
        ($builder:expr, $name:literal, $index:tt, $other:tt) => {
            $builder.property(
                $name,
                |call| Ok(this(call)?.inner_size.get().$index.into()),
                |call| {
                    let this = this(call)?;
                    let mut size = this.inner_size.get();
                    size.$index = call.get(0)?;
                    this.set_inner_size(size.0, size.1);
                    Ok(Value::Void)
                },
            )
        };
    }
    let builder = size!(builder, "width", 0, 1);
    let builder = size!(builder, "height", 1, 0);
    let builder = size!(builder, "innerWidth", 0, 1);
    let builder = size!(builder, "innerHeight", 1, 0);
    let builder = builder
        .property(
            "zoomNumer",
            |call| Ok(this(call)?.zoom.get().0.into()),
            |call| {
                let this = this(call)?;
                this.zoom.set((call.get(0)?, this.zoom.get().1));
                Ok(Value::Void)
            },
        )
        .property(
            "zoomDenom",
            |call| Ok(this(call)?.zoom.get().1.into()),
            |call| {
                let this = this(call)?;
                this.zoom.set((this.zoom.get().0, call.get(0)?));
                Ok(Value::Void)
            },
        );
    builder.property(
        "stayOnTop",
        |call| Ok(this(call)?.flag("stayOnTop").into()),
        |call| {
            let this = this(call)?;
            let stays_on_top = call.arg(0).truthy();
            this.set_number("stayOnTop", stays_on_top.into());
            this.change(WindowChange::StaysOnTop(stays_on_top));
            engine().windows.rearrange();
            Ok(Value::Void)
        },
    )
}

/// 動作に影響しない値と、`action` に伝えるイベント。
fn passive_members(builder: ClassBuilder) -> ClassBuilder {
    let builder = inert!(builder, {
        "left" => 0,
        "top" => 0,
        "minWidth" => 0,
        "minHeight" => 0,
        "maxWidth" => 0,
        "maxHeight" => 0,
        "layerLeft" => 0,
        "layerTop" => 0,
        "focusable" => true,
        "innerSunken" => false,
        "borderStyle" => 2,
        "showScrollBars" => false,
        "useMouseKey" => false,
        "trapKey" => false,
        "imeMode" => 0,
        "waitVSync" => false,
        "hintDelay" => DEFAULT_HINT_DELAY,
        "enableTouch" => false,
    });
    let builder = ignored!(
        builder,
        ["setMaskRegion", "removeMaskRegion", "registerMessageReceiver"]
    );
    events!(builder, {
        "onResize"(),
        "onMouseEnter"(),
        "onMouseLeave"(),
        "onClick"("x", "y"),
        "onDoubleClick"("x", "y"),
        "onMouseDown"("x", "y", "button", "shift"),
        "onMouseUp"("x", "y", "button", "shift"),
        "onMouseMove"("x", "y", "shift"),
        "onMouseWheel"("shift", "delta", "x", "y"),
        "onTouchDown"("x", "y", "cx", "cy", "id"),
        "onTouchUp"("x", "y", "cx", "cy", "id"),
        "onTouchMove"("x", "y", "cx", "cy", "id"),
        "onTouchScaling"("startdistance", "currentdistance", "cx", "cy", "flag"),
        "onTouchRotate"("startangle", "currentangle", "distance", "cx", "cy", "flag"),
        "onMultiTouch"(),
        "onKeyDown"("key", "shift"),
        "onKeyUp"("key", "shift"),
        "onKeyPress"("key"),
        "onFileDrop"("files"),
        "onPopupHide"(),
        "onActivate"(),
        "onDeactivate"(),
        "onDisplayRotate"("orientation", "angle", "bpp", "width", "height"),
    })
}
