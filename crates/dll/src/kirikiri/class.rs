//! DLL がクラスや関数を作り、オブジェクトを扱うための関数。

use std::{cell::RefCell, rc::Rc};

use krkrz_core::engine::engine;
use krkrz_tjs2::{Call, Error, Foreign, Kind, Native, NativeClass, Object, Result, Str, Value};

use super::string::constant_text;
use super::{
    object::{self, Lent, check},
    value::{self, Parameters, text, wide},
};
use crate::runtime::{Arguments, HostFunction, call, state, with};

/// 登録された、クラスの名前。番号は、並びの順。
#[derive(Default)]
struct ClassNames(RefCell<Vec<Str>>);

/// DLL が作ったクラスに付ける、インスタンスを区別する番号。
struct ClassNumber(std::cell::Cell<i32>);

impl Native for ClassNumber {}

/// 値を返す関数を呼び、置かれた結果を読む。
fn call_for_value(run: impl FnOnce(u32) -> Result<u64>) -> Result<Value> {
    let result = with(|runtime| runtime.allocate(value::VALUE_SIZE));
    let answer = run(result).and_then(check).map(|_| value::load(result));
    value::clear(result);
    with(|runtime| runtime.release(result));
    answer
}

/// 参照が 1 つあるオブジェクトを、DLL に渡す。
fn give(object: Object) -> Result<u64> {
    Ok(object::reference(&object).into())
}

fn create_method(arguments: &mut Arguments) -> Result<u64> {
    let function = arguments.long();
    give(Object::closure(move |given: &Call| {
        let this = Lent::new(given.this);
        let parameters = Parameters::new(given.args);
        let count = given.args.len() as u32;
        call_for_value(|result| call(function, &[result, count, parameters.list, this.0]))
    }))
}

struct Property {
    getter: u32,
    setter: u32,
}

impl Foreign for Property {
    fn is_property(&self) -> bool {
        true
    }

    fn get(&self, name: Option<&Str>, _: u32, this: Option<&Object>) -> Result<Value> {
        if name.is_some() {
            return Err(Error::MemberNotFound);
        }
        if self.getter == 0 {
            return Err(Error::AccessDenied);
        }
        let this = Lent::new(this);
        call_for_value(|result| call(self.getter, &[result, this.0]))
    }

    fn set(&self, name: Option<&Str>, value: &Value, _: u32, this: Option<&Object>) -> Result<()> {
        if name.is_some() {
            return Err(Error::MemberNotFound);
        }
        if self.setter == 0 {
            return Err(Error::AccessDenied);
        }
        let this = Lent::new(this);
        let parameters = Parameters::new(std::slice::from_ref(value));
        check(call(self.setter, &[parameters.first(), this.0])?)?;
        Ok(())
    }
}

/// `create` は、インスタンスに付けるデータを作る DLL の関数。
fn create_class(name: Str, create: u32) -> Object {
    let number = Rc::new(ClassNumber((-1).into()));
    let class = Object::new(Kind::NativeClass(NativeClass {
        name,
        create: Box::new({
            let number = number.clone();
            move |instance| {
                let data = if create == 0 { 0 } else { call(create, &[])? as u32 };
                object::add_instance(instance, number.0.get(), data);
                Ok(())
            }
        }),
    }));
    class.attach(number);
    class
}

/// オブジェクトを作り、そのクラスも `address` に書く。
fn create_builtin(class: &str, address: u32) -> Result<u64> {
    let global = krkrz_tjs2::global();
    let class = global.get(class)?;
    if address != 0 {
        let class = object::reference(class.object()?);
        with(|runtime| runtime.memory().set_long(address, class));
    }
    give(class.object()?.create(&[])?.object()?.clone())
}

fn required(address: u32) -> Result<Object> {
    object::find(address).ok_or(Error::InvalidObject)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("tjs_int32 ::TJSRegisterNativeClass(const tjs_char *)", |a| {
        let name = wide(a.long());
        let state = state::<ClassNames>();
        let mut names = state.0.borrow_mut();
        let known = names.iter().position(|known| *known == name);
        Ok(known.unwrap_or_else(|| {
            names.push(name);
            names.len() - 1
        }) as u64)
    }),
    ("const tjs_char * ::TJSFindNativeClassName(tjs_int32)", |a| {
        let number = usize::try_from(a.int()).ok();
        let names = state::<ClassNames>();
        let name = number.and_then(|number| names.0.borrow().get(number).cloned());
        Ok(name.map_or(0, |name| constant_text(&name.to_string()).into()))
    }),
    // DLL が持てる `tTJSNI_BaseLayer` は自分で登録したものだけで、対応するオブジェクトはない。
    (
        "iTJSDispatch2 * ::TVPGetObjectFrom_NI_BaseLayer(tTJSNI_BaseLayer *)",
        |_| Ok(0),
    ),
    ("tjs_int32 ::TJSFindNativeClassID(const tjs_char *)", |a| {
        const NONE: u64 = 0xffff_ffff;
        let name = wide(a.long());
        let names = state::<ClassNames>();
        let known = names.0.borrow().iter().position(|known| *known == name);
        Ok(known.map_or(NONE, |index| index as u64))
    }),
    (
        "tTJSNativeClassMethod * ::TJSCreateNativeClassMethod(tTJSNativeClassMethodCallback)",
        create_method,
    ),
    (
        "tTJSNativeClassMethod * ::TJSCreateNativeClassConstructor(tTJSNativeClassMethodCallback)",
        create_method,
    ),
    (
        "tTJSNativeClassProperty * ::TJSCreateNativeClassProperty(tTJSNativeClassPropertyGetCallback,tTJSNativeClassPropertySetCallback)",
        |a| {
            let (getter, setter) = (a.long(), a.long());
            give(Object::new(Kind::Foreign(Box::new(Property { getter, setter }))))
        },
    ),
    (
        "tTJSNativeClassForPlugin * ::TJSCreateNativeClassForPlugin(const ttstr &,tTJSCreateNativeInstance)",
        |a| {
            let (name, create) = (text(a.long()), a.long());
            give(create_class(name, create))
        },
    ),
    (
        "void ::TJSNativeClassSetClassID(tTJSNativeClass *,tjs_int32)",
        |a| {
            let (class, number) = (required(a.long())?, a.int());
            if let Some(holder) = class.native::<ClassNumber>() {
                holder.0.set(number);
            }
            Ok(0)
        },
    ),
    (
        "void ::TJSNativeClassRegisterNCM(tTJSNativeClass *,const tjs_char *,iTJSDispatch2 *,const tjs_char *,tTJSNativeInstanceType,tjs_uint32)",
        |a| {
            let (class, name, member) = (required(a.long())?, wide(a.long()), a.long());
            let (_, _, flags) = (a.long(), a.long(), a.long());
            class.put(name, Value::Object(object::find(member), None), flags);
            object::release(member);
            Ok(0)
        },
    ),
    ("iTJSDispatch2 * ::TJSCreateArrayObject(iTJSDispatch2 * *)", |a| {
        create_builtin("Array", a.long())
    }),
    (
        "iTJSDispatch2 * ::TJSCreateDictionaryObject(iTJSDispatch2 * *)",
        |a| create_builtin("Dictionary", a.long()),
    ),
    ("iTJSDispatch2 * ::TJSCreateCustomObject()", |_| {
        give(Object::plain())
    }),
    ("tjs_int ::TJSGetArrayElementCount(iTJSDispatch2 *)", |a| {
        let array = required(a.long())?;
        let items = array
            .items()
            .ok_or_else(|| Error::message("配列ではありません"))?;
        Ok(items.borrow().len() as u64)
    }),
    (
        "tjs_int ::TJSCopyArrayElementTo(iTJSDispatch2 *,tTJSVariant *,tjs_uint,tjs_int)",
        |a| {
            let (array, target) = (required(a.long())?, a.long());
            let (start, count) = (a.long() as usize, usize::try_from(a.int()).unwrap_or(usize::MAX));
            let items = array
                .items()
                .ok_or_else(|| Error::message("配列ではありません"))?;
            let copied: Vec<Value> = items.borrow().iter().skip(start).take(count).cloned().collect();
            for (index, item) in (0..).zip(&copied) {
                value::assign(target + index * value::VALUE_SIZE, item);
            }
            Ok(copied.len() as u64)
        },
    ),
    ("void ::TJSDoRehash()", |_| Ok(0)),
    ("void ::TJSThrowNullAccess()", |_| {
        Err(Value::NULL.object().err().unwrap_or(Error::InvalidObject))
    }),
    ("void ::TJSThrowDivideByZero()", |_| {
        Err(Error::message("0 で除算をしようとしました"))
    }),
    ("iTJSDispatch2 * ::TVPGetScriptDispatch()", |_| {
        give(krkrz_tjs2::global())
    }),
    (
        "bool ::TVPRegisterGlobalObject(const tjs_char *,iTJSDispatch2 *)",
        |a| {
            let (name, object) = (wide(a.long()), object::find(a.long()));
            krkrz_tjs2::global().put(name, Value::Object(object, None), 0);
            Ok(1)
        },
    ),
    ("bool ::TVPRemoveGlobalObject(const tjs_char *)", |a| {
        Ok(krkrz_tjs2::global().delete_member(&wide(a.long()))?.into())
    }),
    (
        "iTJSDispatch2 * ::TVPCreateEventObject(const tjs_char *,iTJSDispatch2 *,iTJSDispatch2 *)",
        |a| {
            let (kind, target, source) = (wide(a.long()), object::find(a.long()), object::find(a.long()));
            let event = Object::dictionary();
            event.define("type", kind.into());
            event.define("target", target.into());
            event.define("source", source.into());
            give(event)
        },
    ),
    ("bool ::TVPGetCommandLine(const tjs_char *,tTJSVariant *)", |a| {
        let (name, target) = (wide(a.long()).to_string(), a.long());
        let Some(argument) = engine().argument(&name) else {
            return Ok(0);
        };
        value::assign(target, &argument.into());
        Ok(1)
    }),
];
