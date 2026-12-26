//! 乱数と `Math.RandomGenerator` クラス。

use std::{
    cell::{Cell, RefCell},
    hash::{BuildHasher, RandomState},
    rc::Rc,
};

use crate::{Call, ClassBuilder, Native, Object, Result, Value};

/// SplitMix64
struct Generator(u64);

impl Generator {
    fn from_entropy() -> Self {
        Self(FIXED_SEED.get().unwrap_or_else(|| RandomState::new().hash_one(0)))
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ value >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ value >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ value >> 31
    }

    fn real(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// このスレッドの乱数を、いつも同じ並びにする。動作を比べる検証用。
pub fn fix_random(seed: u64) {
    FIXED_SEED.set(Some(seed));
    SHARED.replace(Generator(seed));
}

thread_local! {
    static FIXED_SEED: Cell<Option<u64>> = const { Cell::new(None) };
    static SHARED: RefCell<Generator> = RefCell::new(Generator::from_entropy());
}

pub fn shared_real() -> f64 {
    SHARED.with_borrow_mut(Generator::real)
}

struct RandomGenerator(RefCell<Generator>);

impl Native for RandomGenerator {}

fn next(call: &Call) -> Result<u64> {
    Ok(call.native::<RandomGenerator>()?.0.borrow_mut().next())
}

fn randomize(call: &Call) -> Result<Value> {
    let generator = match call.given(0) {
        Some(Value::Object(Some(state), _)) => Generator(state.get("state")?.int()? as u64),
        Some(seed) => Generator(seed.int()? as u64),
        None => Generator::from_entropy(),
    };
    *call.native::<RandomGenerator>()?.0.borrow_mut() = generator;
    Ok(Value::Void)
}

pub fn register(global: &Object) {
    let class = ClassBuilder::new("RandomGenerator", |this| {
        this.attach(Rc::new(RandomGenerator(RefCell::new(Generator::from_entropy()))));
    })
    .constructor(randomize)
    .method("randomize", randomize)
    .method("random", |call| {
        Ok(call.native::<RandomGenerator>()?.0.borrow_mut().real().into())
    })
    .method("random32", |call| Ok((next(call)? >> 32).into()))
    .method("random63", |call| Ok((next(call)? >> 1).into()))
    .method("random64", |call| Ok(next(call)?.into()))
    .method("serialize", |call| {
        let state = Object::dictionary();
        state.define("state", call.native::<RandomGenerator>()?.0.borrow().0.into());
        Ok(state.into())
    })
    .register(global);
    if let Some(math) = global
        .slot(&"Math".into())
        .and_then(|math| math.as_object().cloned())
    {
        math.put(
            "RandomGenerator".into(),
            Value::bound(class, None),
            crate::flag::STATIC,
        );
    }
}
