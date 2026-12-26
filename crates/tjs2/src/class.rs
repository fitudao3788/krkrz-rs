//! エンジン側で実装するクラスの組み立て。

use crate::{
    Object, Str, Value,
    object::{Kind, NativeClass, NativeFn, flag},
};

/// エンジン側で実装するクラスを組み立てる。
pub struct ClassBuilder {
    name: Str,
    class: Object,
}

impl ClassBuilder {
    /// `create` は、インスタンスにエンジン側のデータを付ける。
    pub fn new(name: &str, create: fn(&Object)) -> Self {
        let name = Str::from(name);
        let class = Object::new(Kind::NativeClass(NativeClass {
            name: name.clone(),
            create: Box::new(move |instance| {
                create(instance);
                Ok(())
            }),
        }));
        // 派生したクラスの `finalize` から呼べるように、空の関数を用意する。
        Self { name, class }.method("finalize", |_| Ok(Value::Void))
    }

    /// すでにあるクラスに機能を足す。`owner` にそのクラスがなければ作る。
    pub fn extend(owner: &Object, name: &str) -> Self {
        let key = Str::from(name);
        match owner.slot(&key).as_ref().and_then(Value::as_object) {
            Some(class) => Self {
                name: key,
                class: class.clone(),
            },
            None => {
                let new = Self::new(name, |_| {});
                owner.put(key, Value::bound(new.class.clone(), None), 0);
                new
            }
        }
    }

    /// クラスと同じ名前の、`new` で呼ばれる関数。
    pub fn constructor(self, function: NativeFn) -> Self {
        let name = self.name.to_string();
        self.method(&name, function)
    }

    pub fn method(self, name: &str, function: NativeFn) -> Self {
        self.class
            .define(name, Value::bound(Object::function(function), None));
        self
    }

    pub fn property(self, name: &str, getter: NativeFn, setter: NativeFn) -> Self {
        self.define_property(name, Some(getter), Some(setter), 0)
    }

    pub fn getter(self, name: &str, getter: NativeFn) -> Self {
        self.define_property(name, Some(getter), None, 0)
    }

    /// インスタンスには写さず、クラス自身だけが持つ関数。
    pub fn static_method(self, name: &str, function: NativeFn) -> Self {
        self.class.put(
            name.into(),
            Value::bound(Object::function(function), None),
            flag::STATIC,
        );
        self
    }

    pub fn static_property(self, name: &str, getter: NativeFn, setter: Option<NativeFn>) -> Self {
        self.define_property(name, Some(getter), setter, flag::STATIC)
    }

    pub fn constant(self, name: &str, value: impl Into<Value>) -> Self {
        self.class.put(name.into(), value.into(), flag::STATIC);
        self
    }

    fn define_property(
        self,
        name: &str,
        getter: Option<NativeFn>,
        setter: Option<NativeFn>,
        flags: u32,
    ) -> Self {
        let property = Object::new(Kind::Property(getter, setter));
        self.class.put(name.into(), Value::bound(property, None), flags);
        self
    }

    pub fn build(self) -> Object {
        self.class
    }

    pub fn register(self, owner: &Object) -> Object {
        owner.put(self.name, Value::bound(self.class.clone(), None), 0);
        self.class
    }
}
