//! スクリプトのオブジェクトとメンバー。

use std::{
    any::Any,
    cell::{Cell, RefCell},
    rc::Rc,
};

use crate::{Error, Result, Str, Value, code::Code, runtime, string::StrMap, value::FromValue, vm};

/// メンバーの操作のしかた。
pub mod flag {
    pub const ENSURE: u32 = 0x200;
    pub const MUST_EXIST: u32 = 0x400;
    pub const IGNORE_PROPERTY: u32 = 0x800;
    pub const HIDDEN: u32 = 0x1000;
    pub const STATIC: u32 = 0x1_0000;
}

pub struct Call<'a> {
    pub this: Option<&'a Object>,
    pub args: &'a [Value],
}

impl<'a> Call<'a> {
    /// 省略された引数は `Void` とする。
    pub fn arg(&self, index: usize) -> &'a Value {
        self.args.get(index).unwrap_or(&Value::Void)
    }

    pub fn given(&self, index: usize) -> Option<&'a Value> {
        self.args.get(index).filter(|value| !value.is_void())
    }

    pub fn require(&self, count: usize) -> Result<()> {
        if self.args.len() < count {
            Err(Error::BadParameterCount)
        } else {
            Ok(())
        }
    }

    pub fn get<T: FromValue>(&self, index: usize) -> Result<T> {
        T::from_value(self.arg(index))
    }

    /// 省略されているときは `default` とする。
    pub fn get_or<T: FromValue>(&self, index: usize, default: T) -> Result<T> {
        self.given(index).map_or(Ok(default), T::from_value)
    }

    pub fn this(&self) -> Result<&'a Object> {
        self.this.ok_or(Error::InvalidObject)
    }

    pub fn native<T: Native>(&self) -> Result<Rc<T>> {
        self.this()?
            .native()
            .ok_or_else(|| Error::message("ネイティブクラスのインスタンスではありません"))
    }
}

pub type NativeFn = fn(&Call) -> Result<Value>;

/// スクリプトのオブジェクトに結びつく、エンジン側のデータ。
pub trait Native: Any {
    /// オブジェクトが無効化されるときに呼ばれる。
    fn invalidate(&self) {}
}

/// 処理系の外で作られ、スクリプトから使われるオブジェクト。
pub trait Foreign: Any {
    fn is_property(&self) -> bool {
        false
    }

    fn invoke(&self, _call: &Call) -> Result<Value> {
        Err(Error::InvalidType)
    }

    fn create(&self, _args: &[Value]) -> Result<Value> {
        Err(Error::InvalidType)
    }

    /// 名前がなければ、オブジェクト自身をプロパティとして読む。
    fn get(&self, _name: Option<&Str>, _flags: u32, _this: Option<&Object>) -> Result<Value> {
        Err(Error::MemberNotFound)
    }

    fn set(&self, _name: Option<&Str>, _value: &Value, _flags: u32, _this: Option<&Object>) -> Result<()> {
        Err(Error::MemberNotFound)
    }

    fn call_member(&self, _name: &Str, _call: &Call) -> Result<Value> {
        Err(Error::MemberNotFound)
    }
}

/// 状態を持つ関数の中身。
pub type NativeClosure = dyn Fn(&Call) -> Result<Value>;
/// 作ったオブジェクトに、エンジン側の用意をする処理。
pub type Setup = dyn Fn(&Object) -> Result<()>;

pub enum Kind {
    Plain,
    Code(Rc<Code>),
    Function(NativeFn),
    /// 状態を持つ関数。
    Closure(Box<NativeClosure>),
    Property(Option<NativeFn>, Option<NativeFn>),
    NativeClass(NativeClass),
    Array(RefCell<Vec<Value>>),
    Dictionary,
    Foreign(Box<dyn Foreign>),
}

pub struct NativeClass {
    pub name: Str,
    /// インスタンスにエンジン側のデータを付ける。
    pub create: Box<Setup>,
}

pub struct Object(Rc<Data>);

struct Data {
    kind: Kind,
    members: RefCell<StrMap<Slot>>,
    natives: RefCell<Vec<Rc<dyn Native>>>,
    class_names: RefCell<Vec<Str>>,
    state: Cell<State>,
    call_missing: Cell<bool>,
    /// 参照がなくなったときに `finalize` を呼ぶ。
    finalizable: Cell<bool>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Valid,
    Finalizing,
    Invalid,
}

struct Slot {
    value: Value,
    /// 値の `this` が持ち主自身。循環参照を避けるため、値からは省いてある。
    bound_to_owner: bool,
    hidden: bool,
    is_static: bool,
}

impl Clone for Object {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl PartialEq for Object {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        let is_last = Rc::strong_count(&self.0) == 1;
        if is_last && self.0.finalizable.get() && self.0.state.get() == State::Valid && runtime::is_running()
        {
            let _ = self.invalidate();
        }
    }
}

impl Object {
    pub fn new(kind: Kind) -> Self {
        Self(Rc::new(Data {
            kind,
            members: RefCell::default(),
            natives: RefCell::default(),
            class_names: RefCell::default(),
            state: Cell::new(State::Valid),
            call_missing: Cell::new(false),
            finalizable: Cell::new(false),
        }))
    }

    pub fn plain() -> Self {
        Self::new(Kind::Plain)
    }

    pub fn dictionary() -> Self {
        Self::new(Kind::Dictionary)
    }

    pub fn array(items: Vec<Value>) -> Self {
        Self::new(Kind::Array(RefCell::new(items)))
    }

    pub fn function(function: NativeFn) -> Self {
        Self::new(Kind::Function(function))
    }

    pub fn closure(function: impl Fn(&Call) -> Result<Value> + 'static) -> Self {
        Self::new(Kind::Closure(Box::new(function)))
    }

    /// クラスのインスタンス。参照がなくなると `finalize` が呼ばれる。
    pub fn instance() -> Self {
        let object = Self::plain();
        object.0.finalizable.set(true);
        object
    }

    pub fn kind(&self) -> &Kind {
        &self.0.kind
    }

    pub fn code(&self) -> Option<&Rc<Code>> {
        match &self.0.kind {
            Kind::Code(code) => Some(code),
            _ => None,
        }
    }

    pub fn items(&self) -> Option<&RefCell<Vec<Value>>> {
        match &self.0.kind {
            Kind::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn is_dictionary(&self) -> bool {
        matches!(self.0.kind, Kind::Dictionary)
    }

    pub fn address(&self) -> usize {
        Rc::as_ptr(&self.0) as *const () as usize
    }

    pub fn downgrade(&self) -> WeakObject {
        WeakObject(Rc::downgrade(&self.0))
    }

    pub fn is_valid(&self) -> bool {
        self.0.state.get() != State::Invalid
    }

    pub fn set_call_missing(&self, enabled: bool) {
        self.0.call_missing.set(enabled);
    }

    pub fn attach(&self, native: Rc<dyn Native>) {
        self.0.natives.borrow_mut().push(native);
    }

    pub fn native<T: Native>(&self) -> Option<Rc<T>> {
        self.0.natives.borrow().iter().rev().find_map(|native| {
            let native: Rc<dyn Any> = native.clone();
            native.downcast().ok()
        })
    }

    pub fn add_class_name(&self, name: Str) {
        self.0.class_names.borrow_mut().push(name);
    }

    /// 派生クラスから基底クラスの順。
    pub fn class_names(&self) -> Vec<Str> {
        self.0.class_names.borrow().clone()
    }

    pub fn is_instance_of(&self, class: &Str) -> bool {
        let kind = match &self.0.kind {
            Kind::Code(code) => code.kind_name(),
            Kind::Function(_) | Kind::Closure(_) => "Function",
            Kind::Property(..) => "Property",
            Kind::NativeClass(_) => "Class",
            Kind::Array(_) => "Array",
            Kind::Dictionary => "Dictionary",
            Kind::Foreign(foreign) if foreign.is_property() => "Property",
            Kind::Foreign(_) => "Function",
            Kind::Plain => "",
        };
        class.eq_str("Object") || class.eq_str(kind) || self.0.class_names.borrow().contains(class)
    }

    pub fn invalidate(&self) -> Result<bool> {
        if self.0.state.get() != State::Valid {
            return Ok(false);
        }
        self.0.state.set(State::Finalizing);
        let finalizer = self.slot(&Str::from("finalize"));
        let result = match finalizer {
            Some(function) => call_value(&function, Some(self), &[]).map(|_| ()),
            None => Ok(()),
        };
        let natives = std::mem::take(&mut *self.0.natives.borrow_mut());
        for native in natives.iter().rev() {
            native.invalidate();
        }
        self.0.state.set(State::Invalid);
        let members = std::mem::take(&mut *self.0.members.borrow_mut());
        drop(members);
        drop(natives);
        result.map(|()| true)
    }

    fn restore(&self, slot: &Slot) -> Value {
        match &slot.value {
            Value::Object(object, _) if slot.bound_to_owner => {
                Value::Object(object.clone(), Some(self.clone()))
            }
            value => value.clone(),
        }
    }

    /// 自身が持つメンバーを、プロパティを呼ばずに読む。
    pub fn slot(&self, name: &Str) -> Option<Value> {
        self.0.members.borrow().get(name).map(|slot| self.restore(slot))
    }

    /// プロパティを呼ばずにメンバーを作る。
    pub fn put(&self, name: Str, value: Value, flags: u32) {
        let (value, bound_to_owner) = match value {
            Value::Object(object, Some(this)) if this == *self => (Value::Object(object, None), true),
            value => (value, false),
        };
        let slot = Slot {
            value,
            bound_to_owner,
            hidden: flags & flag::HIDDEN != 0,
            is_static: flags & flag::STATIC != 0,
        };
        // 古い値の後始末でスクリプトが動くことがあるため、借用を終えてから破棄する。
        let previous = self.0.members.borrow_mut().insert(name, slot);
        drop(previous);
    }

    pub fn define(&self, name: &str, value: Value) {
        self.put(name.into(), value, 0);
    }

    /// プロパティを呼ばずに、メンバーの一覧を写し取る。
    pub fn members(&self) -> Vec<(Str, Value)> {
        let members = self.0.members.borrow();
        members
            .iter()
            .filter(|(_, slot)| !slot.hidden)
            .map(|(name, slot)| (name.clone(), self.restore(slot)))
            .collect()
    }

    pub fn member_count(&self) -> usize {
        self.0.members.borrow().len()
    }

    pub fn clear_members(&self) {
        let members = std::mem::take(&mut *self.0.members.borrow_mut());
        drop(members);
    }

    /// クラスのメンバーを、`target` を `this` としてすべて写す。
    pub fn register_members(&self, target: &Object) {
        let members: Vec<_> = {
            let members = self.0.members.borrow();
            members
                .iter()
                .filter(|(_, slot)| !slot.is_static)
                .map(|(name, slot)| (name.clone(), slot.value.clone(), slot.hidden))
                .collect()
        };
        for (name, value, hidden) in members {
            let value = match value {
                Value::Object(Some(object), _) => Value::bound(object, Some(target.clone())),
                value => value,
            };
            target.put(name, value, if hidden { flag::HIDDEN } else { 0 });
        }
    }

    fn check_valid(&self) -> Result<()> {
        if self.is_valid() {
            Ok(())
        } else {
            Err(Error::InvalidObject)
        }
    }

    /// 自身のメンバー、共有のメソッド、`missing` の順に探す。
    fn find(&self, name: &Str) -> Result<Option<Value>> {
        if let Some(value) = self.slot(name) {
            return Ok(Some(value));
        }
        if let Kind::Array(_) = self.0.kind
            && let Some(Value::Object(method, _)) = runtime::array_class().slot(name)
        {
            return Ok(Some(Value::Object(method, Some(self.clone()))));
        }
        self.call_missing(false, name, Value::Void)
    }

    fn call_missing(&self, is_set: bool, name: &Str, value: Value) -> Result<Option<Value>> {
        if !self.0.call_missing.replace(false) {
            return Ok(None);
        }
        let holder = Object::new(Kind::Dictionary);
        holder.define("value", value);
        let access = Object::new(Kind::Property(Some(missing_get), Some(missing_set)));
        let access = Value::bound(access, Some(holder.clone()));
        let args = [Value::from(is_set), Value::from(name.clone()), access];
        let result = self.call_member(&Str::from("missing"), &args, self);
        self.0.call_missing.set(true);
        let handled = result?.truthy();
        Ok(handled.then(|| holder.slot(&Str::from("value")).unwrap_or_default()))
    }

    pub fn get(&self, name: &str) -> Result<Value> {
        self.get_member(&name.into(), 0, self)
    }

    pub fn set(&self, name: &str, value: impl Into<Value>) -> Result<()> {
        self.set_member(&name.into(), value.into(), flag::ENSURE, self)
    }

    pub fn call(&self, name: &str, args: &[Value]) -> Result<Value> {
        let name = Str::from(name);
        self.call_member(&name, args, self)
            .map_err(|error| error.with_member(|| name.to_string()))
    }

    pub fn get_member(&self, name: &Str, flags: u32, this: &Object) -> Result<Value> {
        self.check_valid()?;
        if let Some(index) = self.array_index(name) {
            return self.get_index(index, flags, this);
        }
        if let Some(items) = self.items()
            && (name.eq_str("count") || name.eq_str("length"))
        {
            return Ok(items.borrow().len().into());
        }
        if let Kind::Foreign(foreign) = &self.0.kind {
            return foreign.get(Some(name), flags, Some(this));
        }
        match self.find(name)? {
            Some(value) => read_value(value, flags, this),
            None if flags & flag::ENSURE != 0 => {
                self.put(name.clone(), Value::Void, 0);
                Ok(Value::Void)
            }
            None if self.is_dictionary() && flags & flag::MUST_EXIST == 0 => Ok(Value::Void),
            None => self.through_base(|base| base.get_member(name, flags, this)),
        }
    }

    pub fn set_member(&self, name: &Str, value: Value, flags: u32, this: &Object) -> Result<()> {
        self.check_valid()?;
        if let Some(index) = self.array_index(name) {
            return self.set_index(index, value, flags, this);
        }
        if let Some(items) = self.items()
            && (name.eq_str("count") || name.eq_str("length"))
        {
            let count = usize::try_from(value.int()?).unwrap_or(0);
            let removed = {
                let mut items = items.borrow_mut();
                let removed = if count < items.len() {
                    items.split_off(count)
                } else {
                    Vec::new()
                };
                items.resize(count, Value::Void);
                removed
            };
            drop(removed);
            return Ok(());
        }
        if let Kind::Foreign(foreign) = &self.0.kind {
            return foreign.set(Some(name), &value, flags, Some(this));
        }
        let current = self.slot(name);
        if current.is_none() {
            if self.0.call_missing.get() && self.call_missing(true, name, value.clone())?.is_some() {
                return Ok(());
            }
            let ensure = flags & flag::ENSURE != 0;
            if self.super_getter().is_some() && (!ensure || flags & flag::IGNORE_PROPERTY == 0) {
                let found = self
                    .through_base(|base| base.set_member(name, value.clone(), flags & !flag::ENSURE, this));
                if !matches!(found, Err(Error::MemberNotFound)) {
                    return found;
                }
            }
            if !ensure {
                return Err(Error::MemberNotFound);
            }
        }
        if flags & flag::IGNORE_PROPERTY == 0
            && let Some(Value::Object(Some(object), bound)) = &current
            && object.is_property()
        {
            return object.write_property(value, bound.as_ref().or(Some(this)));
        }
        self.put(name.clone(), value, flags);
        Ok(())
    }

    pub fn call_member(&self, name: &Str, args: &[Value], this: &Object) -> Result<Value> {
        self.check_valid()?;
        if let Some(index) = self.array_index(name) {
            return call_value(&self.get_index(index, 0, this)?, Some(this), args);
        }
        if let Kind::Foreign(foreign) = &self.0.kind {
            return foreign.call_member(
                name,
                &Call {
                    this: Some(this),
                    args,
                },
            );
        }
        match self.find(name)? {
            Some(function) => call_value(&function, Some(this), args),
            None => self.through_base(|base| base.call_member(name, args, this)),
        }
    }

    pub fn create_member(&self, name: &Str, args: &[Value], this: &Object) -> Result<Value> {
        let class = self.get_member(name, 0, this)?;
        class.object()?.create(args)
    }

    pub fn delete_member(&self, name: &Str) -> Result<bool> {
        self.check_valid()?;
        if let (Some(index), Some(items)) = (self.array_index(name), self.items()) {
            let mut items = items.borrow_mut();
            let Some(index) = resolve_index(index, items.len()).filter(|&index| index < items.len()) else {
                return Ok(false);
            };
            let removed = items.remove(index);
            drop(items);
            drop(removed);
            return Ok(true);
        }
        let removed = self.0.members.borrow_mut().shift_remove(name);
        Ok(removed.is_some())
    }

    /// 配列で、数字だけの名前なら添字として扱う。
    fn array_index(&self, name: &Str) -> Option<i64> {
        self.items()?;
        let units = name.units();
        let digits = units.strip_prefix(&[b'-' as u16]).unwrap_or(units);
        if digits.is_empty()
            || !digits
                .iter()
                .all(|unit| (b'0' as u16..=b'9' as u16).contains(unit))
        {
            return None;
        }
        Value::from(name.clone()).int().ok()
    }

    pub fn get_index(&self, index: i64, flags: u32, this: &Object) -> Result<Value> {
        let Some(items) = self.items() else {
            return self.get_member(&Value::from(index).string()?, flags, this);
        };
        self.check_valid()?;
        let value = {
            let items = items.borrow();
            resolve_index(index, items.len()).and_then(|index| items.get(index).cloned())
        };
        match value {
            Some(value) => read_value(value, flags, this),
            None if flags & flag::MUST_EXIST != 0 => Err(Error::MemberNotFound),
            None => Ok(Value::Void),
        }
    }

    pub fn set_index(&self, index: i64, value: Value, flags: u32, this: &Object) -> Result<()> {
        let Some(items) = self.items() else {
            return self.set_member(&Value::from(index).string()?, value, flags, this);
        };
        self.check_valid()?;
        let length = items.borrow().len();
        let index = resolve_index(index, length).ok_or(Error::MemberNotFound)?;
        if flags & flag::IGNORE_PROPERTY == 0 {
            let current = items.borrow().get(index).cloned();
            if let Some(Value::Object(Some(object), bound)) = &current
                && object.is_property()
            {
                return object.write_property(value, bound.as_ref().or(Some(this)));
            }
        }
        let previous = {
            let mut items = items.borrow_mut();
            if index >= items.len() {
                items.resize(index + 1, Value::Void);
            }
            std::mem::replace(&mut items[index], value)
        };
        drop(previous);
        Ok(())
    }

    pub fn is_property(&self) -> bool {
        match &self.0.kind {
            Kind::Property(..) => true,
            Kind::Code(code) => code.is_property(),
            Kind::Foreign(foreign) => foreign.is_property(),
            _ => false,
        }
    }

    pub fn read_property(&self, this: Option<&Object>) -> Result<Value> {
        self.check_valid()?;
        match &self.0.kind {
            Kind::Property(Some(getter), _) => getter(&Call { this, args: &[] }),
            Kind::Property(None, _) => Err(Error::AccessDenied),
            Kind::Code(code) if code.is_property() => {
                let getter = code.getter.borrow().clone().ok_or(Error::AccessDenied)?;
                getter.invoke(&[], this)
            }
            Kind::Foreign(foreign) => foreign.get(None, 0, this),
            _ => Err(Error::InvalidType),
        }
    }

    pub fn write_property(&self, value: Value, this: Option<&Object>) -> Result<()> {
        self.check_valid()?;
        match &self.0.kind {
            Kind::Property(_, Some(setter)) => setter(&Call { this, args: &[value] }).map(|_| ()),
            Kind::Property(_, None) => Err(Error::AccessDenied),
            Kind::Code(code) if code.is_property() => {
                let setter = code.setter.borrow().clone().ok_or(Error::AccessDenied)?;
                setter.invoke(&[value], this).map(|_| ())
            }
            Kind::Foreign(foreign) => foreign.set(None, &value, 0, this),
            _ => Err(Error::InvalidType),
        }
    }

    /// 関数として呼ぶ。クラスでは、`this` にメンバーを登録する。
    pub fn invoke(&self, args: &[Value], this: Option<&Object>) -> Result<Value> {
        self.check_valid()?;
        let call = Call { this, args };
        match &self.0.kind {
            Kind::Code(code) if code.is_property() => Err(Error::InvalidType),
            Kind::Code(code) => vm::call(self, code, args, this),
            Kind::Function(function) => function(&call),
            Kind::Closure(function) => function(&call),
            Kind::NativeClass(class) => {
                let this = call.this()?;
                this.add_class_name(class.name.clone());
                self.register_members(this);
                (class.create)(this)?;
                Ok(Value::Void)
            }
            Kind::Foreign(foreign) => foreign.invoke(&call),
            _ => Err(Error::InvalidType),
        }
    }

    /// `new`
    pub fn create(&self, args: &[Value]) -> Result<Value> {
        self.check_valid()?;
        let name = match &self.0.kind {
            Kind::Code(code) if code.is_class() => code.name.clone(),
            Kind::NativeClass(class) if class.name.eq_str("Array") => {
                return Ok(Object::array(Vec::new()).into());
            }
            Kind::NativeClass(class) if class.name.eq_str("Dictionary") => {
                return Ok(Object::dictionary().into());
            }
            Kind::NativeClass(class) => class.name.clone(),
            Kind::Foreign(foreign) => return foreign.create(args),
            _ => return Err(Error::InvalidType),
        };
        let instance = Object::instance();
        self.invoke(&[], Some(&instance))?;
        // 名前の同じメンバーがコンストラクター。省略もできる。
        match self.call_member(&name, args, &instance) {
            Err(Error::MemberNotFound) => {}
            result => drop(result?),
        }
        Ok(instance.into())
    }

    fn super_getter(&self) -> Option<Object> {
        self.code()?.super_getter.borrow().clone()
    }

    /// 基底クラスで見つかるまで、宣言の後ろから順に試す。
    fn through_base<T>(&self, mut operation: impl FnMut(&Object) -> Result<T>) -> Result<T> {
        let Some(getter) = self.super_getter() else {
            return Err(Error::MemberNotFound);
        };
        let code = getter.code().expect("基底クラスの取得はスクリプトの関数");
        for &start in code.super_positions.iter().rev() {
            let base = vm::call_from(&getter, code, start, &[], None)?;
            match operation(base.object()?) {
                Err(Error::MemberNotFound) => {}
                result => return result,
            }
        }
        Err(Error::MemberNotFound)
    }
}

#[derive(Clone, Default)]
pub struct WeakObject(std::rc::Weak<Data>);

impl WeakObject {
    pub fn upgrade(&self) -> Option<Object> {
        self.0.upgrade().map(Object)
    }
}

fn missing_get(call: &Call) -> Result<Value> {
    Ok(call.this()?.slot(&Str::from("value")).unwrap_or_default())
}

fn missing_set(call: &Call) -> Result<Value> {
    call.this()?.define("value", call.arg(0).clone());
    Ok(Value::Void)
}

/// `this`、`global` の順に、メンバーが見つかるまで試す。
pub fn in_scope<T>(this: Option<&Object>, operation: impl Fn(&Object, &Object) -> Result<T>) -> Result<T> {
    let global = runtime::global();
    match this {
        Some(this) if *this != global => match operation(this, this) {
            Err(Error::MemberNotFound) => operation(&global, &global),
            result => result,
        },
        _ => operation(&global, &global),
    }
}

/// 負の添字は末尾から数える。
fn resolve_index(index: i64, length: usize) -> Option<usize> {
    usize::try_from(if index < 0 { index + length as i64 } else { index }).ok()
}

fn read_value(value: Value, flags: u32, this: &Object) -> Result<Value> {
    if flags & flag::IGNORE_PROPERTY == 0
        && let Value::Object(Some(object), bound) = &value
        && object.is_property()
        && object.is_valid()
    {
        return object.read_property(bound.as_ref().or(Some(this)));
    }
    Ok(value)
}

/// 値を関数として呼ぶ。プロパティなら、読み取った結果を呼ぶ。
pub fn call_value(function: &Value, this: Option<&Object>, args: &[Value]) -> Result<Value> {
    let Value::Object(Some(object), bound) = function else {
        return Err(Error::InvalidType);
    };
    let this = bound.as_ref().or(this);
    if object.is_property() {
        return call_value(&object.read_property(this)?, this, args);
    }
    object.invoke(args, this)
}
