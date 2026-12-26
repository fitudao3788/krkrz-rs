//! ウィンドウを使わずに、レイヤーの木を `Bitmap` に描くクラス。

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use krkrz_graphics::Bitmap;
use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value, WeakObject};

use super::{
    bitmap::ScriptBitmap,
    layer::{Manager, TreeOwner, layer_of},
};
use crate::{engine::engine, events::report};

pub struct BitmapLayerTreeOwner {
    myself: Weak<Self>,
    object: RefCell<WeakObject>,
    manager: RefCell<Option<Rc<Manager>>>,
    /// 描いた結果を持つ `Bitmap` のオブジェクト。
    bitmap: RefCell<Value>,
}

impl Native for BitmapLayerTreeOwner {
    fn invalidate(&self) {
        self.manager.take();
        self.bitmap.take();
    }
}

impl TreeOwner for BitmapLayerTreeOwner {
    fn owner(&self) -> Option<Object> {
        self.object.borrow().upgrade()
    }

    fn set_cursor(&self, cursor: i64) {
        self.tell("onSetMouseCursor", &[cursor.into()]);
    }

    fn set_cursor_position(&self, x: i32, y: i32) {
        self.tell("onSetCursorPos", &[x.into(), y.into()]);
    }

    fn set_hint(&self, text: &str) {
        self.tell("onSetHintText", &[text.into()]);
    }
}

/// 画像を描く必要のあるもの。
#[derive(Default)]
pub struct BitmapOwners(RefCell<Vec<Weak<BitmapLayerTreeOwner>>>);

impl BitmapOwners {
    pub fn draw(&self) {
        self.0.borrow_mut().retain(|owner| owner.strong_count() > 0);
        let owners: Vec<_> = self.0.borrow().iter().filter_map(Weak::upgrade).collect();
        owners.iter().for_each(|owner| owner.draw());
    }
}

impl BitmapLayerTreeOwner {
    pub fn add_manager(&self) -> Result<Rc<Manager>> {
        if self.manager.borrow().is_some() {
            return Err(Error::message("プライマリレイヤーは 1 つしか作れません"));
        }
        let manager = Manager::new(self.myself.clone());
        self.manager.replace(Some(manager.clone()));
        Ok(manager)
    }

    fn manager(&self) -> Option<Rc<Manager>> {
        self.manager.borrow().clone()
    }

    fn tell(&self, event: &str, args: &[Value]) {
        if let Some(owner) = self.owner() {
            report(owner.call(event, args), event);
        }
    }

    fn draw(&self) {
        let bitmap = self
            .bitmap
            .borrow()
            .as_object()
            .and_then(Object::native::<ScriptBitmap>);
        let Some((bitmap, manager)) = bitmap.zip(self.manager()) else {
            return;
        };
        let mut image = bitmap.take();
        let size = |image: &Bitmap| (image.width(), image.height());
        let before = size(&image);
        let is_changed = manager.draw(&mut image);
        let after = size(&image);
        bitmap.replace(image);
        if before != after {
            self.tell("onResizeLayer", &[after.0.into(), after.1.into()]);
        }
        if is_changed {
            self.tell("onChangeLayerImage", &[]);
        }
    }

    fn size(&self) -> (i32, i32) {
        self.manager()
            .and_then(|manager| manager.primary())
            .map_or((0, 0), |primary| primary.size())
    }
}

fn this(call: &Call) -> Result<Rc<BitmapLayerTreeOwner>> {
    call.native()
}

/// レイヤーの木に、入力があったことにする。
fn fire(call: &Call, count: usize, operation: impl FnOnce(&Manager) -> Result<()>) -> Result<Value> {
    call.require(count)?;
    this(call)?
        .manager()
        .map_or(Ok(()), |manager| operation(&manager))?;
    Ok(Value::Void)
}

fn touch(call: &Call, event: &str) -> Result<Value> {
    fire(call, 5, |manager| {
        manager.touch(
            event,
            (call.get(0)?, call.get(1)?),
            (call.get(2)?, call.get(3)?),
            call.get(4)?,
        )
    })
}

fn create(object: &Object) {
    object.attach(Rc::new_cyclic(|myself| BitmapLayerTreeOwner {
        myself: myself.clone(),
        object: RefCell::new(object.downgrade()),
        manager: RefCell::default(),
        bitmap: RefCell::default(),
    }));
}

pub fn register(global: &Object) {
    let builder = ClassBuilder::new("BitmapLayerTreeOwner", create)
        .constructor(|call| {
            let this = this(call)?;
            let class = krkrz_tjs2::global().get("Bitmap")?;
            this.bitmap.replace(class.object()?.create(&[])?);
            engine().bitmap_owners.0.borrow_mut().push(this.myself.clone());
            Ok(Value::Void)
        })
        .method("fireClick", |call| {
            fire(call, 2, |manager| manager.click(call.get(0)?, call.get(1)?))
        })
        .method("fireDoubleClick", |call| {
            fire(call, 2, |manager| {
                manager.double_click(call.get(0)?, call.get(1)?)
            })
        })
        .method("fireMouseDown", |call| {
            fire(call, 4, |manager| {
                manager.mouse_down(call.get(0)?, call.get(1)?, call.get(2)?, call.get(3)?)
            })
        })
        .method("fireMouseUp", |call| {
            fire(call, 4, |manager| {
                manager.mouse_up(call.get(0)?, call.get(1)?, call.get(2)?, call.get(3)?)
            })
        })
        .method("fireMouseMove", |call| {
            fire(call, 3, |manager| {
                manager.mouse_move(call.get(0)?, call.get(1)?, call.get(2)?)
            })
        })
        .method("fireMouseWheel", |call| {
            fire(call, 4, |manager| {
                manager.wheel(call.get(0)?, call.get(1)?, call.get(2)?, call.get(3)?)
            })
        })
        .method("fireReleaseCapture", |call| {
            fire(call, 0, |manager| {
                manager.release_capture();
                Ok(())
            })
        })
        .method("fireMouseOutOfWindow", |call| fire(call, 0, Manager::mouse_leave))
        .method("fireTouchDown", |call| touch(call, "onTouchDown"))
        .method("fireTouchUp", |call| touch(call, "onTouchUp"))
        .method("fireTouchMove", |call| touch(call, "onTouchMove"))
        .method("fireTouchScaling", |call| {
            fire(call, 5, |manager| manager.gesture("onTouchScaling", call.args))
        })
        .method("fireTouchRotate", |call| {
            fire(call, 6, |manager| manager.gesture("onTouchRotate", call.args))
        })
        .method("fireMultiTouch", |call| {
            fire(call, 0, |manager| manager.gesture("onMultiTouch", &[]))
        })
        .method("fireKeyDown", |call| {
            fire(call, 2, |manager| {
                manager.key("onKeyDown", call.get(0)?, call.get(1)?)
            })
        })
        .method("fireKeyUp", |call| {
            fire(call, 2, |manager| {
                manager.key("onKeyUp", call.get(0)?, call.get(1)?)
            })
        })
        .method("fireKeyPress", |call| {
            fire(call, 1, |manager| {
                let character = match call.arg(0) {
                    Value::String(text) => text.to_string(),
                    code => char::from_u32(code.int()? as u32).unwrap_or_default().to_string(),
                };
                manager.key_press(&character)
            })
        })
        .method("fireDisplayRotate", |call| fire(call, 5, |_| Ok(())))
        .method("fireRecheckInputState", |call| {
            fire(call, 0, Manager::recheck_mouse)
        })
        .getter("width", |call| Ok(this(call)?.size().0.into()))
        .getter("height", |call| Ok(this(call)?.size().1.into()))
        .getter("bitmap", |call| {
            let this = this(call)?;
            this.draw();
            let bitmap = this.bitmap.borrow().clone();
            Ok(bitmap)
        })
        .getter("layerTreeOwnerInterface", |_| Ok(0.into()))
        .property(
            "focusedLayer",
            |call| {
                let focused = this(call)?.manager().and_then(|manager| manager.focused());
                Ok(focused.map_or(Value::NULL, |layer| layer.owner_value()))
            },
            |call| {
                let layer = call
                    .arg(0)
                    .as_object()
                    .map(|_| layer_of(call.arg(0)))
                    .transpose()?;
                this(call)?
                    .manager()
                    .map_or(Ok(false), |manager| manager.focus(layer))?;
                Ok(Value::Void)
            },
        )
        .getter("primaryLayer", |call| {
            let primary = this(call)?.manager().and_then(|manager| manager.primary());
            Ok(primary.map_or(Value::NULL, |layer| layer.owner_value()))
        });
    // スクリプトが上書きして使うイベント。
    let events = [
        "onSetMouseCursor",
        "onGetCursorPos",
        "onSetCursorPos",
        "onReleaseMouseCapture",
        "onSetHintText",
        "onResizeLayer",
        "onChangeLayerImage",
        "onSetAttentionPoint",
        "onDisableAttentionPoint",
        "onSetImeMode",
        "onResetImeMode",
    ];
    events
        .into_iter()
        .fold(builder, |builder, event| {
            builder.method(event, |_| Ok(Value::Void))
        })
        .register(global);
}
