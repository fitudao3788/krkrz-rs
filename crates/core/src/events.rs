//! スクリプトに送るイベントの待ち行列。

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use krkrz_tjs2::{Error, Object, Result, Value, WeakObject, call_value};

use crate::engine::engine;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Priority {
    #[default]
    Normal,
    Exclusive,
    Idle,
}

impl Priority {
    pub fn from_mode(mode: i64) -> Self {
        match mode {
            1 => Self::Exclusive,
            2 => Self::Idle,
            _ => Self::Normal,
        }
    }

    pub fn mode(self) -> i64 {
        match self {
            Self::Normal => 0,
            Self::Exclusive => 1,
            Self::Idle => 2,
        }
    }
}

struct Event {
    target: Object,
    name: Cow<'static, str>,
    args: Vec<Value>,
    priority: Priority,
    sequence: u64,
}

#[derive(Default)]
pub struct EventQueue {
    events: RefCell<VecDeque<Event>>,
    continuous: RefCell<Vec<Value>>,
    /// 配信を始めてから加わったものは、次の回に回す。
    sequence: Cell<u64>,
    exclusive_posted: Cell<bool>,
    pub disabled: Cell<bool>,
    is_delivering_continuous: Cell<bool>,
    /// 継続の配信の間隔 (ミリ秒)。0 なら毎回配信する。
    continuous_interval: Cell<f64>,
    next_continuous: Cell<f64>,
}

impl EventQueue {
    pub fn post(
        &self,
        target: &Object,
        name: impl Into<Cow<'static, str>>,
        args: Vec<Value>,
        priority: Priority,
    ) {
        if priority == Priority::Exclusive {
            self.exclusive_posted.set(true);
        }
        let sequence = self.sequence.get();
        self.events.borrow_mut().push_back(Event {
            target: target.clone(),
            name: name.into(),
            args,
            priority,
            sequence,
        });
    }

    pub fn count(&self, target: &Object, name: &str) -> usize {
        self.events
            .borrow()
            .iter()
            .filter(|event| event.target == *target && event.name == name)
            .count()
    }

    /// `target` への `name` のイベントを取り消し、その数を返す。
    pub fn cancel_named(&self, target: &Object, name: &str) -> usize {
        let mut removed = Vec::new();
        self.events.borrow_mut().retain_mut(|event| {
            let is_target = event.target == *target && event.name == name;
            if is_target {
                removed.push(std::mem::take(&mut event.args));
            }
            !is_target
        });
        removed.len()
    }

    pub fn cancel(&self, target: &Object) {
        let mut removed = Vec::new();
        self.events.borrow_mut().retain_mut(|event| {
            let is_target = event.target == *target;
            if is_target {
                removed.append(&mut event.args);
            }
            !is_target
        });
    }

    fn take(&self, priority: Priority, until: u64) -> Option<Event> {
        let mut events = self.events.borrow_mut();
        let position = events
            .iter()
            .position(|event| event.priority == priority && event.sequence <= until)?;
        events.remove(position)
    }

    fn deliver_priority(&self, priority: Priority, until: u64) {
        while let Some(event) = self.take(priority, until) {
            if event.target.is_valid() {
                report(event.target.call(&event.name, &event.args), &event.name);
            }
            if priority != Priority::Exclusive && self.exclusive_posted.get() {
                return;
            }
        }
    }

    /// 排他、通常、アイドル、継続の順に配信する。
    pub fn deliver(&self, deliver_inputs: impl FnOnce()) {
        if self.disabled.get() {
            return;
        }
        let until = self.sequence.get();
        self.sequence.set(until + 1);
        self.exclusive_posted.set(false);
        self.deliver_priority(Priority::Exclusive, until);
        if self.exclusive_posted.get() {
            return;
        }
        deliver_inputs();
        if self.exclusive_posted.get() {
            return;
        }
        self.deliver_priority(Priority::Normal, until);
        if self.exclusive_posted.get() {
            return;
        }
        self.deliver_priority(Priority::Idle, until);
        self.deliver_continuous();
    }

    pub fn add_continuous(&self, handler: Value) {
        let mut handlers = self.continuous.borrow_mut();
        if !handlers.iter().any(|known| known.identical(&handler)) {
            handlers.push(handler);
        }
    }

    pub fn remove_continuous(&self, handler: &Value) {
        let mut handlers = self.continuous.borrow_mut();
        if let Some(position) = handlers.iter().position(|known| known.identical(handler)) {
            // 配信中の番号がずれないよう、取り除くのは後にする。
            handlers[position] = Value::Void;
        }
    }

    /// 1 秒間に継続の配信をする回数の上限。
    pub fn limit_continuous(&self, frequency: Option<f64>) {
        self.continuous_interval
            .set(frequency.map_or(0.0, |frequency| 1000.0 / frequency));
        self.next_continuous.set(0.0);
    }

    /// 継続の配信をする時刻になったかどうか。
    fn is_continuous_due(&self, now: f64) -> bool {
        /// 画面の更新のずれで 1 回遅れないように、この分は早くてもよいことにする (ミリ秒)。
        const TOLERANCE: f64 = 4.0;
        let (interval, next) = (self.continuous_interval.get(), self.next_continuous.get());
        if now + TOLERANCE < next {
            return false;
        }
        // 大きく遅れた分は取り戻さない。
        let is_late = now > next + interval;
        self.next_continuous
            .set(if is_late { now } else { next } + interval);
        true
    }

    fn deliver_continuous(&self) {
        let now = engine().platform.now();
        if !self.is_continuous_due(now as f64) || self.is_delivering_continuous.replace(true) {
            return;
        }
        let tick = Value::from(now);
        let mut position = 0;
        loop {
            let handler = self.continuous.borrow().get(position).cloned();
            let Some(handler) = handler else { break };
            if !handler.is_void()
                && let Err(error) = call_value(&handler, None, std::slice::from_ref(&tick))
            {
                self.remove_continuous(&handler);
                report::<Value>(Err(error), "continuous");
            }
            if self.exclusive_posted.get() {
                break;
            }
            position += 1;
        }
        self.continuous.borrow_mut().retain(|handler| !handler.is_void());
        self.is_delivering_continuous.set(false);
    }
}

/// スクリプトのオブジェクトにイベントを知らせる。`is_posted` なら、後で処理する列に入れる。
pub fn fire(owner: &Object, event: &'static str, args: Vec<Value>, is_posted: bool) {
    if is_posted {
        engine().events.post(owner, event, args, Priority::Normal);
    } else {
        report(owner.call(event, &args), event);
    }
}

/// 捕まえられなかった例外を `System.exceptionHandler` に渡し、なければ知らせる。
pub fn report<T>(result: Result<T>, place: &str) {
    let Err(error) = result else { return };
    let engine = engine();
    if engine.is_terminating() {
        return;
    }
    engine.log(&format!("例外 ({place}): {error}"));
    engine.log_error();
    let handler = krkrz_tjs2::global()
        .get("System")
        .and_then(|system| system.object()?.get("exceptionHandler"));
    if let Ok(handler) = handler
        && handler.as_object().is_some()
        && call_value(&handler, None, &[error.clone().into_value()]).is_ok_and(|handled| handled.truthy())
    {
        return;
    }
    engine.fail(&error);
}

/// `new Timer(owner, "action")` のように、結果を知らせる相手を受け取るクラスの共通部分。
#[derive(Default)]
pub struct Action {
    owner: RefCell<WeakObject>,
    target: RefCell<Value>,
    name: RefCell<String>,
}

impl Action {
    pub fn construct(&self, this: &Object, target: &Value, name: Option<&Value>) -> Result<()> {
        self.owner.replace(this.downgrade());
        self.target.replace(target.clone());
        self.name.replace(name.map_or(Ok("action".into()), |name| {
            name.string().map(|name| name.to_string())
        })?);
        Ok(())
    }

    /// 持ち主のスクリプト上のオブジェクト。無効になっていれば `None`。
    pub fn owner(&self) -> Option<Object> {
        self.owner.borrow().upgrade().filter(Object::is_valid)
    }

    pub fn target(&self) -> Value {
        self.target.borrow().clone()
    }

    pub fn clear(&self) {
        let previous = self.target.take();
        drop(previous);
    }

    /// イベントの内容を辞書にして、相手の関数に渡す。
    pub fn invoke(&self, this: &Object, event: &str, members: &[(&str, Value)]) -> Result<Value> {
        let target = self.target();
        let Value::Object(Some(object), bound) = &target else {
            return Ok(Value::Void);
        };
        let argument = event_object(this, event, members);
        let name = self.name.borrow().clone();
        if name.is_empty() {
            return call_value(&target, None, &[argument]);
        }
        let this = bound.as_ref().unwrap_or(object);
        match object.call_member(&name.as_str().into(), &[argument], this) {
            Err(Error::MemberNotFound) => Ok(Value::Void),
            result => result,
        }
    }
}

pub fn event_object(target: &Object, event: &str, members: &[(&str, Value)]) -> Value {
    let argument = Object::dictionary();
    argument.define("type", event.into());
    argument.define("target", target.clone().into());
    for (name, value) in members {
        argument.define(name, value.clone());
    }
    argument.into()
}

pub type SharedQueue = Rc<EventQueue>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_continuous_events() {
        let count = |frequency: Option<f64>| {
            let events = EventQueue::default();
            events.limit_continuous(frequency);
            let steps = (0..60).map(|step| (1000 + step * 1000 / 60) as f64);
            steps.filter(|now| events.is_continuous_due(*now)).count()
        };
        assert_eq!(count(None), 60);
        assert_eq!(count(Some(60.0)), 60);
        assert!((44..=46).contains(&count(Some(45.0))), "{}", count(Some(45.0)));
        assert_eq!(count(Some(30.0)), 30);
        assert_eq!(count(Some(15.0)), 15);
    }
}
