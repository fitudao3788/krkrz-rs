//! `PSBFile`。シナリオや、複数の画像をまとめたファイルをスクリプトの値として見せる。

use std::{cell::RefCell, rc::Rc};

use krkrz_psb::{Document, Value as PsbValue};
use krkrz_tjs2::{Call, ClassBuilder, Native, Object, Result, Value};

use crate::engine::engine;

#[derive(Default)]
struct PsbFile {
    document: RefCell<Option<Document>>,
    /// 一度組み立てた値。
    root: RefCell<Option<Value>>,
}

impl Native for PsbFile {}

fn convert(value: PsbValue) -> Value {
    match value {
        PsbValue::Null => Value::Void,
        PsbValue::Bool(value) => i64::from(value).into(),
        PsbValue::Integer(value) => value.into(),
        PsbValue::Real(value) => value.into(),
        PsbValue::String(text) => text.as_str().into(),
        PsbValue::Numbers(numbers) => Object::array(numbers.into_iter().map(Value::from).collect()).into(),
        PsbValue::Chunk(chunk) => Value::Octet(chunk.bytes().into()),
        PsbValue::List(list) => Object::array(list.iter().map(convert).collect()).into(),
        PsbValue::Object(object) => {
            let dictionary = Object::dictionary();
            object
                .iter()
                .for_each(|(name, value)| dictionary.define(name, convert(value)));
            dictionary.into()
        }
    }
}

fn load(call: &Call) -> Result<Value> {
    let file: Rc<PsbFile> = call.native()?;
    let document = engine().storage.borrow_mut().document(&call.get::<String>(0)?);
    file.root.take();
    let is_loaded = document.is_ok();
    file.document.replace(document.ok());
    Ok(i64::from(is_loaded).into())
}

pub fn register(global: &Object) {
    ClassBuilder::new("PSBFile", |object| object.attach(Rc::new(PsbFile::default())))
        .constructor(|call| {
            if call.given(0).is_some() {
                // 読めなかったことは、`root` が void になることで分かる。
                load(call)?;
            }
            Ok(Value::Void)
        })
        .method("load", load)
        .getter("root", |call| {
            let file: Rc<PsbFile> = call.native()?;
            let Some(document) = file.document.borrow().clone() else {
                return Ok(Value::Void);
            };
            Ok(file
                .root
                .borrow_mut()
                .get_or_insert_with(|| convert(document.root()))
                .clone())
        })
        .register(global);
}
