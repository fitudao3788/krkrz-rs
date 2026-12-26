//! `AsyncTrigger` クラス。

use std::{cell::Cell, rc::Rc};

use krkrz_tjs2::{Call, ClassBuilder, Native, Object, Result, Value};

use crate::{
    engine::engine,
    events::{Action, Priority},
};

struct AsyncTrigger {
    action: Action,
    cached: Cell<bool>,
    mode: Cell<Priority>,
}

impl Native for AsyncTrigger {
    fn invalidate(&self) {
        self.cancel();
        self.action.clear();
    }
}

impl AsyncTrigger {
    fn cancel(&self) {
        if let Some(owner) = self.action.owner() {
            engine().events.cancel(&owner);
        }
    }

    fn trigger(&self) {
        if self.cached.get() {
            self.cancel();
        }
        if let Some(owner) = self.action.owner() {
            engine()
                .events
                .post(&owner, "onFire", Vec::new(), self.mode.get());
        }
    }
}

fn this(call: &Call) -> Result<Rc<AsyncTrigger>> {
    call.native()
}

pub fn register(global: &Object) {
    ClassBuilder::new("AsyncTrigger", |object| {
        object.attach(Rc::new(AsyncTrigger {
            action: Action::default(),
            cached: Cell::new(true),
            mode: Cell::default(),
        }));
    })
    .constructor(|call| {
        call.require(1)?;
        this(call)?
            .action
            .construct(call.this()?, call.arg(0), call.given(1))?;
        Ok(Value::Void)
    })
    .method("trigger", |call| {
        this(call)?.trigger();
        Ok(Value::Void)
    })
    .method("cancel", |call| {
        this(call)?.cancel();
        Ok(Value::Void)
    })
    .method("onFire", |call| {
        this(call)?.action.invoke(call.this()?, "onFire", &[])
    })
    .property(
        "cached",
        |call| Ok(this(call)?.cached.get().into()),
        |call| {
            let this = this(call)?;
            if this.cached.replace(call.get(0)?) != this.cached.get() {
                this.cancel();
            }
            Ok(Value::Void)
        },
    )
    .property(
        "mode",
        |call| Ok(this(call)?.mode.get().mode().into()),
        |call| {
            let this = this(call)?;
            let mode = Priority::from_mode(call.get(0)?);
            if this.mode.replace(mode) != mode {
                this.cancel();
            }
            Ok(Value::Void)
        },
    )
    .register(global);
}
