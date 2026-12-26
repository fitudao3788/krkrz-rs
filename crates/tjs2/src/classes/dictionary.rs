use super::array::save_struct;
use crate::{ClassBuilder, Object, Value, runtime, structure};

pub fn register(global: &Object) {
    ClassBuilder::new("Dictionary", |_| {})
        .constructor(|_| Ok(Value::Void))
        // 原作でも、呼べるだけで何もしない。
        .static_method("load", |_| Ok(Value::Void))
        .static_method("save", |_| Ok(Value::Void))
        .static_method("saveStruct", save_struct)
        .static_method("loadStruct", |call| {
            runtime::load_structure(
                &call.arg(0).string()?.to_string(),
                &call.arg(1).string()?.to_string(),
            )
        })
        .static_method("assign", |call| {
            call.require(1)?;
            let target = call.this()?;
            let source = match call.arg(0) {
                Value::Object(_, Some(this)) => this,
                value => value.object()?,
            };
            let members = match source.items() {
                Some(items) => {
                    let items = items.borrow();
                    let pairs = items.as_chunks::<2>().0.iter();
                    pairs
                        .map(|pair| Ok((pair[0].string()?, pair[1].clone())))
                        .collect::<crate::Result<Vec<_>>>()?
                }
                None => source.members(),
            };
            if call.args.get(1).is_none_or(Value::truthy) {
                target.clear_members();
            }
            for (name, value) in members {
                target.put(name, value, 0);
            }
            Ok(Value::Void)
        })
        .static_method("assignStruct", |call| {
            call.require(1)?;
            structure::assign_structure(call.this()?, call.arg(0))?;
            Ok(Value::Void)
        })
        .static_method("clear", |call| {
            call.this()?.clear_members();
            Ok(Value::Void)
        })
        .register(global);
}
