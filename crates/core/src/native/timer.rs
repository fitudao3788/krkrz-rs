//! `Timer` クラス。

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use krkrz_tjs2::{Call, ClassBuilder, Native, Object, Result, Value};

use crate::{
    engine::engine,
    events::{Action, Priority},
};

/// これより多く遅れたら、遅れた分を取り戻さない。
const MAX_CATCH_UP: u64 = 40;

struct Timer {
    action: Action,
    /// ミリ秒。
    interval: Cell<f64>,
    enabled: Cell<bool>,
    capacity: Cell<i32>,
    mode: Cell<Priority>,
    next: Cell<f64>,
}

impl Native for Timer {
    fn invalidate(&self) {
        self.enabled.set(false);
        self.cancel();
        self.action.clear();
    }
}

impl Timer {
    fn cancel(&self) {
        if let Some(owner) = self.action.owner() {
            engine().events.cancel(&owner);
        }
    }

    fn restart(&self) {
        self.next
            .set(engine().platform.now() as f64 + self.interval.get());
    }

    fn fire(&self, now: u64) {
        let (now, interval) = (now as f64, self.interval.get());
        if !self.enabled.get() || interval <= 0.0 || self.next.get() >= now {
            return;
        }
        let mut count = ((now - self.next.get()) / interval) as u64 + 1;
        if count > MAX_CATCH_UP {
            count = 1;
            self.next.set(now + interval);
        } else {
            self.next.set(self.next.get() + count as f64 * interval);
        }
        let Some(owner) = self.action.owner() else { return };
        let events = &engine().events;
        let capacity = if self.capacity.get() == 0 {
            65535
        } else {
            self.capacity.get() as u64
        };
        let waiting = events.count(&owner, "onTimer") as u64;
        for _ in 0..count.min(capacity.saturating_sub(waiting)) {
            events.post(&owner, "onTimer", Vec::new(), self.mode.get());
        }
    }
}

#[derive(Default)]
pub struct Timers(RefCell<Vec<Weak<Timer>>>);

impl Timers {
    pub fn fire(&self, now: u64) {
        self.0.borrow_mut().retain(|timer| timer.strong_count() > 0);
        let timers: Vec<_> = self.0.borrow().iter().filter_map(Weak::upgrade).collect();
        for timer in timers {
            timer.fire(now);
        }
    }
}

fn this(call: &Call) -> Result<Rc<Timer>> {
    call.native()
}

pub fn register(global: &Object) {
    ClassBuilder::new("Timer", |object| {
        let timer = Rc::new(Timer {
            action: Action::default(),
            interval: Cell::new(1000.0),
            enabled: Cell::new(true),
            capacity: Cell::new(6),
            mode: Cell::default(),
            next: Cell::new(0.0),
        });
        engine().timers.0.borrow_mut().push(Rc::downgrade(&timer));
        timer.restart();
        object.attach(timer);
    })
    .constructor(|call| {
        call.require(1)?;
        this(call)?
            .action
            .construct(call.this()?, call.arg(0), call.given(1))?;
        Ok(Value::Void)
    })
    .method("onTimer", |call| {
        this(call)?.action.invoke(call.this()?, "onTimer", &[])
    })
    .property(
        "interval",
        |call| Ok(this(call)?.interval.get().into()),
        |call| {
            let this = this(call)?;
            this.interval.set(call.get(0)?);
            if this.enabled.get() {
                this.cancel();
                this.restart();
            }
            Ok(Value::Void)
        },
    )
    .property(
        "enabled",
        |call| Ok(this(call)?.enabled.get().into()),
        |call| {
            let this = this(call)?;
            this.enabled.set(call.get(0)?);
            if this.enabled.get() {
                this.restart();
            } else {
                this.cancel();
            }
            Ok(Value::Void)
        },
    )
    .property(
        "capacity",
        |call| Ok(this(call)?.capacity.get().into()),
        |call| {
            this(call)?.capacity.set(call.get(0)?);
            Ok(Value::Void)
        },
    )
    .property(
        "mode",
        |call| Ok(this(call)?.mode.get().mode().into()),
        |call| {
            this(call)?.mode.set(Priority::from_mode(call.get(0)?));
            Ok(Value::Void)
        },
    )
    .register(global);
}
