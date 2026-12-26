use crate::{ClassBuilder, Object, Value};

pub fn register(global: &Object) {
    ClassBuilder::new("Exception", |this| {
        this.define("message", "".into());
        this.define("trace", "".into());
    })
    .constructor(|call| {
        let this = call.this()?;
        this.set("message", call.arg(0).clone())?;
        this.set("trace", call.arg(1).clone())?;
        Ok(Value::Void)
    })
    .register(global);
}
