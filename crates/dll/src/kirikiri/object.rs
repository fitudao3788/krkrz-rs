//! スクリプトのオブジェクトと、DLL の中での `iTJSDispatch2` との橋渡し。

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use krkrz_tjs2::{
    Call, Error, Foreign, Kind, Native, Object, Result, Str, Value, WeakObject, call_value, flag,
};

use super::{
    LentPixels, operate,
    value::{self, Parameters},
};
use crate::runtime::{Arguments, Cleanup, HostFunction, call_virtual, state, try_with, with};

/// `iTJSDispatch2` の関数の並び。
const ADD_REFERENCE: u32 = 0;
const RELEASE: u32 = 1;
const CALL: u32 = 2;
const GET: u32 = 4;
const SET: u32 = 6;
const CREATE: u32 = 18;
const IS_INSTANCE_OF: u32 = 21;

/// 成功と失敗を表す、関数の値。
pub const OK: u64 = 0;
pub const FAIL: u64 = 0xffff_ffff;
pub const MEMBER_NOT_FOUND: u64 = -1001_i32 as u32 as u64;

const TRUE: u64 = 1;
const FALSE: u64 = 2;
const FAILURE: i32 = -1;
const NOT_IMPLEMENTED: i32 = -1002;
const NATIVE_CLASS_CRASH: i32 = -1008;

/// 結果の番号を、関数の値にする。
fn number(code: i32) -> Result<u64> {
    Ok(u64::from(code as u32))
}

/// 番号で表せる失敗は番号に、そのほかは例外にする。
fn error_number(error: Error) -> Result<u64> {
    number(match error {
        Error::MemberNotFound => -1001,
        Error::NotImplemented => NOT_IMPLEMENTED,
        Error::InvalidParameter => -1003,
        Error::BadParameterCount => -1004,
        Error::InvalidType => -1005,
        Error::InvalidObject => -1006,
        Error::AccessDenied => -1007,
        Error::Thrown(_) => return Err(error),
    })
}

/// DLL の関数の値を調べる。
pub fn check(code: u64) -> Result<i32> {
    let code = code as i32;
    Err(match code {
        0.. => return Ok(code),
        -1001 => Error::MemberNotFound,
        NOT_IMPLEMENTED => Error::NotImplemented,
        -1003 => Error::InvalidParameter,
        -1004 => Error::BadParameterCount,
        -1005 => Error::InvalidType,
        -1006 => Error::InvalidObject,
        -1007 => Error::AccessDenied,
        NATIVE_CLASS_CRASH => Error::message("ネイティブクラスのインスタンスではありません"),
        _ => Error::message(format!("DLL の処理が失敗しました ({code})")),
    })
}

/// DLL に渡したオブジェクト。
///
/// DLL は、ほかから使われ続けるもの (`global` など) を、解放したあとも使うことがある。
/// そこで、参照がなくなっても、オブジェクトが生きているうちはアドレスを変えない。
struct Proxy {
    object: WeakObject,
    /// 参照がある間だけ持つ。
    owner: Option<Object>,
    references: u32,
}

#[derive(Default)]
struct Objects {
    table: Cell<u32>,
    proxies: RefCell<HashMap<u32, Proxy>>,
    addresses: RefCell<HashMap<usize, u32>>,
    /// 次に、不要になったアドレスを片付けるときの、`proxies` の数。
    limit: Cell<usize>,
    /// DLL が作ったオブジェクト。
    foreign: RefCell<HashMap<u32, WeakObject>>,
}

impl Objects {
    /// もう使われないアドレスを、ときどきまとめて片付ける。
    fn sweep(&self) {
        const FEWEST: usize = 1024;
        let mut proxies = self.proxies.borrow_mut();
        if proxies.len() < self.limit.get().max(FEWEST) {
            return;
        }
        proxies.retain(|address, proxy| {
            let is_used = proxy.references > 0 || proxy.object.upgrade().is_some();
            if !is_used {
                with(|runtime| runtime.release(*address));
            }
            is_used
        });
        self.limit.set(proxies.len() * 2);
        self.addresses
            .borrow_mut()
            .retain(|_, address| proxies.contains_key(address));
    }
}

/// DLL に渡すために参照を 1 つ増やし、`iTJSDispatch2` のアドレスを返す。
pub fn reference(object: &Object) -> u32 {
    if let Some(made) = object.native::<Made>() {
        add_reference(made.address);
        return made.address;
    }
    let objects = state::<Objects>();
    let known = objects.addresses.borrow().get(&object.address()).copied();
    if let Some(address) = known {
        add_reference(address);
        return address;
    }
    objects.sweep();
    let address = with(|runtime| {
        if objects.table.get() == 0 {
            let table = runtime.table("iTJSDispatch2", Cleanup::Caller, METHODS);
            objects.table.set(table);
        }
        let address = runtime.allocate(16);
        runtime.memory().set_long(address, objects.table.get());
        address
    });
    let proxy = Proxy {
        object: object.downgrade(),
        owner: Some(object.clone()),
        references: 1,
    };
    objects.addresses.borrow_mut().insert(object.address(), address);
    objects.proxies.borrow_mut().insert(address, proxy);
    address
}

/// DLL が作ったオブジェクトの関数を呼ぶ。片付けの済んだものには、何もしない。
fn notify(address: u32, function: u32) {
    let table = with(|runtime| runtime.memory().long(address));
    if table != state::<Objects>().table.get() {
        let _ = call_virtual(address, function, &[]);
    }
}

pub fn add_reference(address: u32) {
    if address == 0 {
        return;
    }
    let objects = state::<Objects>();
    if let Some(proxy) = objects.proxies.borrow_mut().get_mut(&address) {
        proxy.references += 1;
        if proxy.owner.is_none() {
            proxy.owner = proxy.object.upgrade();
        }
        return;
    }
    notify(address, ADD_REFERENCE);
}

pub fn release(address: u32) {
    if address == 0 {
        return;
    }
    let objects = state::<Objects>();
    let mut proxies = objects.proxies.borrow_mut();
    let Some(proxy) = proxies.get_mut(&address) else {
        drop(proxies);
        notify(address, RELEASE);
        return;
    };
    proxy.references = proxy.references.saturating_sub(1);
    if proxy.references == 0 {
        let owner = proxy.owner.take();
        drop(proxies);
        // ここで `finalize` が動くことがある。
        drop(owner);
    }
}

/// `iTJSDispatch2` のアドレスを、スクリプトのオブジェクトにする。参照の数は変えない。
pub fn find(address: u32) -> Option<Object> {
    if address == 0 {
        return None;
    }
    let objects = state::<Objects>();
    if let Some(proxy) = objects.proxies.borrow().get(&address) {
        return proxy.object.upgrade();
    }
    let known = objects
        .foreign
        .borrow()
        .get(&address)
        .and_then(WeakObject::upgrade);
    if known.is_some() {
        return known;
    }
    add_reference(address);
    let is_property = is_property(address);
    let object = Object::new(Kind::Foreign(Box::new(Handle { address, is_property })));
    object.attach(Rc::new(Made { address }));
    objects.foreign.borrow_mut().insert(address, object.downgrade());
    Some(object)
}

fn is_property(address: u32) -> bool {
    let units: Vec<u8> = "Property\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let name = with(|runtime| {
        let name = runtime.allocate(units.len() as u32);
        runtime.memory().write_all(name, &units);
        name
    });
    let answer = call_virtual(address, IS_INSTANCE_OF, &[0, 0, 0, name, 0]);
    with(|runtime| runtime.release(name));
    answer.is_ok_and(|answer| answer as u32 == TRUE as u32)
}

/// DLL が作ったオブジェクトへの参照。なくなるときに、DLL に知らせる。
struct Made {
    address: u32,
}

impl Native for Made {}

impl Drop for Made {
    fn drop(&mut self) {
        // 終了の途中なら、何もしない。
        if try_with(|_| ()).is_some() {
            state::<Objects>().foreign.borrow_mut().remove(&self.address);
            release(self.address);
        }
    }
}

struct Handle {
    address: u32,
    is_property: bool,
}

/// 呼んでいる間だけ使う、文字列と値の場所。
struct Scratch {
    name: u32,
    result: u32,
}

impl Scratch {
    fn new(name: Option<&Str>) -> Self {
        with(|runtime| Self {
            name: name.map_or(0, |name| {
                let bytes = name
                    .units()
                    .iter()
                    .chain(&[0])
                    .flat_map(|unit| unit.to_le_bytes());
                let bytes: Vec<u8> = bytes.collect();
                let address = runtime.allocate(bytes.len() as u32);
                runtime.memory().write_all(address, &bytes);
                address
            }),
            result: runtime.allocate(value::VALUE_SIZE),
        })
    }

    fn value(&self) -> Value {
        value::load(self.result)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        value::clear(self.result);
        with(|runtime| {
            runtime.release(self.name);
            runtime.release(self.result);
        });
    }
}

/// 呼んでいる間だけ、オブジェクトを DLL に渡す。
pub struct Lent(pub u32);

impl Lent {
    pub fn new(object: Option<&Object>) -> Self {
        Self(object.map_or(0, reference))
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        release(self.0);
    }
}

impl Handle {
    fn call(&self, name: Option<&Str>, call: &Call) -> Result<Value> {
        let scratch = Scratch::new(name);
        let this = Lent::new(call.this);
        let parameters = Parameters::new(call.args);
        let count = call.args.len() as u32;
        let arguments = [0, scratch.name, 0, scratch.result, count, parameters.list, this.0];
        check(call_virtual(self.address, CALL, &arguments)?)?;
        Ok(scratch.value())
    }
}

impl Foreign for Handle {
    fn is_property(&self) -> bool {
        self.is_property
    }

    fn invoke(&self, call: &Call) -> Result<Value> {
        self.call(None, call)
    }

    fn create(&self, args: &[Value]) -> Result<Value> {
        let scratch = Scratch::new(None);
        let parameters = Parameters::new(args);
        let arguments = [0, 0, 0, scratch.result, args.len() as u32, parameters.list, 0];
        check(call_virtual(self.address, CREATE, &arguments)?)?;
        // 結果は `tTJSVariant` ではなく、オブジェクトのアドレス。
        let address = with(|runtime| runtime.memory().long(scratch.result));
        let object = find(address);
        release(address);
        Ok(object.into())
    }

    fn get(&self, name: Option<&Str>, flags: u32, this: Option<&Object>) -> Result<Value> {
        let scratch = Scratch::new(name);
        let this = Lent::new(this);
        let arguments = [flags, scratch.name, 0, scratch.result, this.0];
        check(call_virtual(self.address, GET, &arguments)?)?;
        Ok(scratch.value())
    }

    fn set(&self, name: Option<&Str>, value: &Value, flags: u32, this: Option<&Object>) -> Result<()> {
        let scratch = Scratch::new(name);
        let this = Lent::new(this);
        let parameters = Parameters::new(std::slice::from_ref(value));
        let arguments = [flags, scratch.name, 0, parameters.first(), this.0];
        check(call_virtual(self.address, SET, &arguments)?)?;
        Ok(())
    }

    fn call_member(&self, name: &Str, call: &Call) -> Result<Value> {
        self.call(Some(name), call)
    }
}

/// オブジェクトに付けられた、DLL の側のデータ (`iTJSNativeInstance`)。
#[derive(Default)]
struct Instances(RefCell<Vec<(i32, u32)>>);

impl Native for Instances {
    fn invalidate(&self) {
        const INVALIDATE: u32 = 1;
        const DESTRUCT: u32 = 2;
        let instances = std::mem::take(&mut *self.0.borrow_mut());
        for function in [INVALIDATE, DESTRUCT] {
            for (_, instance) in instances.iter().rev().filter(|(_, instance)| *instance != 0) {
                if let Err(error) = call_virtual(*instance, function, &[]) {
                    krkrz_core::engine::engine().log(&error.to_string());
                }
            }
        }
    }
}

pub fn add_instance(object: &Object, class: i32, instance: u32) {
    let instances = object.native::<Instances>().unwrap_or_else(|| {
        let instances = Rc::new(Instances::default());
        object.attach(instances.clone());
        instances
    });
    instances.0.borrow_mut().push((class, instance));
}

fn find_instance(object: &Object, class: i32) -> Option<u32> {
    let instances = object.native::<Instances>()?;
    let instances = instances.0.borrow();
    let found = instances.iter().rev().find(|(known, _)| *known == class);
    found.map(|(_, instance)| *instance)
}

/// メンバーを名前か番号で指す部分。関数の形は、どちらでもほかは同じ。
struct Target {
    object: Object,
    flags: u32,
    name: Option<Str>,
}

impl Target {
    fn by_name(arguments: &mut Arguments) -> Result<Self> {
        let (object, flags, name, _) = (
            arguments.long(),
            arguments.long(),
            arguments.long(),
            arguments.long(),
        );
        Self::new(object, flags, (name != 0).then(|| value::wide(name)))
    }

    fn by_number(arguments: &mut Arguments) -> Result<Self> {
        let (object, flags, number) = (arguments.long(), arguments.long(), arguments.int());
        Self::new(object, flags, Some(number.to_string().into()))
    }

    fn new(object: u32, flags: u32, name: Option<Str>) -> Result<Self> {
        Ok(Self {
            object: find(object).ok_or(Error::InvalidObject)?,
            flags,
            name,
        })
    }

    fn get(&self, this: Option<&Object>) -> Result<Value> {
        match &self.name {
            Some(name) => self
                .object
                .get_member(name, self.flags, this.unwrap_or(&self.object)),
            None if self.object.is_property() => self.object.read_property(this),
            None => Err(Error::NotImplemented),
        }
    }

    fn set(&self, value: Value, this: Option<&Object>) -> Result<()> {
        match &self.name {
            Some(name) => self
                .object
                .set_member(name, value, self.flags, this.unwrap_or(&self.object)),
            None if self.object.is_property() => self.object.write_property(value, this),
            None => Err(Error::NotImplemented),
        }
    }

    /// 指しているオブジェクト自身。
    fn resolve(&self) -> Result<Option<Object>> {
        match &self.name {
            None => Ok(Some(self.object.clone())),
            Some(name) => {
                let value = self.object.get_member(name, flag::MUST_EXIST, &self.object)?;
                Ok(value.as_object().cloned())
            }
        }
    }
}

type FindTarget = fn(&mut Arguments) -> Result<Target>;

fn answer(result: Result<u64>) -> Result<u64> {
    result.or_else(error_number)
}

fn call_function(arguments: &mut Arguments, find_target: FindTarget) -> Result<u64> {
    let target = find_target(arguments)?;
    let (result, count, list, this) = (
        arguments.long(),
        arguments.int(),
        arguments.long(),
        arguments.long(),
    );
    let this = find(this);
    let values = value::load_list(count, list);
    let pixels = state::<LentPixels>();
    pixels.show()?;
    let called = match &target.name {
        Some(name) => target
            .object
            .call_member(name, &values, this.as_ref().unwrap_or(&target.object)),
        None => call_value(&Value::bound(target.object, None), this.as_ref(), &values),
    };
    pixels.refresh()?;
    answer(called.map(|value| {
        value::assign(result, &value);
        0
    }))
}

fn get_property(arguments: &mut Arguments, find_target: FindTarget) -> Result<u64> {
    let target = find_target(arguments)?;
    let (result, this) = (arguments.long(), find(arguments.long()));
    answer(target.get(this.as_ref()).map(|value| {
        value::assign(result, &value);
        0
    }))
}

fn set_property(arguments: &mut Arguments, find_target: FindTarget) -> Result<u64> {
    let target = find_target(arguments)?;
    let (value, this) = (value::load(arguments.long()), find(arguments.long()));
    answer(target.set(value, this.as_ref()).map(|()| 0))
}

/// 名前は `tTJSVariantString` で渡される。
fn set_by_string(arguments: &mut Arguments) -> Result<u64> {
    let (object, flags, name) = (arguments.long(), arguments.long(), arguments.long());
    let name = Str::from_units(with(|runtime| runtime.string_units(name)));
    let target = Target::new(object, flags, Some(name))?;
    let (value, this) = (value::load(arguments.long()), find(arguments.long()));
    answer(target.set(value, this.as_ref()).map(|()| 0))
}

fn count_members(result: u32, object: Option<Object>) -> Result<u64> {
    let Some(object) = object else {
        return number(NOT_IMPLEMENTED);
    };
    let count = object
        .items()
        .map_or_else(|| object.member_count(), |items| items.borrow().len());
    with(|runtime| runtime.memory().set_long(result, count as u32));
    Ok(0)
}

fn enumerate(arguments: &mut Arguments) -> Result<u64> {
    const WITHOUT_VALUES: u32 = 0x10_0000;
    let (object, flags, callback, _) = (
        arguments.long(),
        arguments.long(),
        arguments.long(),
        arguments.long(),
    );
    let object = find(object).ok_or(Error::InvalidObject)?;
    let [function, this] =
        with(|runtime| [callback, callback + 4].map(|address| runtime.memory().long(address)));
    let (function, this) = (find(function), find(this));
    let function = Value::Object(function, this);
    for (name, member) in object.members() {
        let member = match member.as_object() {
            Some(property) if property.is_property() && flags & flag::IGNORE_PROPERTY == 0 => {
                property.read_property(Some(&object))?
            }
            _ => member,
        };
        let mut values = vec![Value::from(name), Value::Integer(0)];
        if flags & WITHOUT_VALUES == 0 {
            values.push(member);
        }
        if !call_value(&function, None, &values)?.truthy() {
            break;
        }
    }
    Ok(0)
}

fn delete(arguments: &mut Arguments, find_target: FindTarget) -> Result<u64> {
    let target = find_target(arguments)?;
    arguments.long();
    let Some(name) = target.name else {
        return number(NOT_IMPLEMENTED);
    };
    let deleted = target.object.delete_member(&name);
    answer(deleted.and_then(|is_deleted| {
        if is_deleted {
            Ok(0)
        } else {
            Err(Error::MemberNotFound)
        }
    }))
}

fn invalidate(arguments: &mut Arguments, find_target: FindTarget) -> Result<u64> {
    let target = find_target(arguments)?;
    arguments.long();
    let invalidated = target.resolve().and_then(|object| match object {
        Some(object) => object.invalidate(),
        None => Ok(false),
    });
    answer(invalidated.map(|changed| if changed { TRUE } else { FALSE }))
}

fn is_valid(arguments: &mut Arguments, find_target: FindTarget) -> Result<u64> {
    let target = find_target(arguments)?;
    arguments.long();
    let is_valid = target
        .resolve()
        .map(|object| object.is_none_or(|object| object.is_valid()));
    answer(is_valid.map(|is_valid| if is_valid { TRUE } else { FALSE }))
}

fn create_object(arguments: &mut Arguments, find_target: FindTarget) -> Result<u64> {
    let target = find_target(arguments)?;
    let (result, count, list, _) = (
        arguments.long(),
        arguments.int(),
        arguments.long(),
        arguments.long(),
    );
    let values = value::load_list(count, list);
    let created = match &target.name {
        Some(name) => target.object.create_member(name, &values, &target.object),
        None => target.object.create(&values),
    };
    answer(created.map(|value| {
        if result != 0 {
            let address = value.as_object().map_or(0, reference);
            with(|runtime| runtime.memory().set_long(result, address));
        }
        0
    }))
}

fn is_instance_of(arguments: &mut Arguments, find_target: FindTarget) -> Result<u64> {
    let target = find_target(arguments)?;
    let (class, _) = (value::wide(arguments.long()), arguments.long());
    let holds = match &target.name {
        None => Ok(target.object.is_instance_of(&class)),
        Some(name) => {
            let member = target.object.get_member(name, flag::MUST_EXIST, &target.object);
            member.map(|member| member.is_instance_of(&class))
        }
    };
    answer(holds.map(|holds| if holds { TRUE } else { FALSE }))
}

fn change(arguments: &mut Arguments, find_target: FindTarget) -> Result<u64> {
    const OPERATION: u32 = 0x1f;
    let mut target = find_target(arguments)?;
    let (result, operand, this) = (arguments.long(), arguments.long(), find(arguments.long()));
    let operation = target.flags & OPERATION;
    target.flags &= !OPERATION;
    let changed = target.get(this.as_ref()).and_then(|value| {
        let value = operate(operation, &value, &value::load(operand))?;
        target.set(value.clone(), this.as_ref())?;
        Ok(value)
    });
    answer(changed.map(|value| {
        value::assign(result, &value);
        0
    }))
}

fn native_instance(arguments: &mut Arguments) -> Result<u64> {
    const REGISTER: u32 = 1;
    let (object, flags, class, pointer) = (
        arguments.long(),
        arguments.long(),
        arguments.int(),
        arguments.long(),
    );
    let object = find(object).ok_or(Error::InvalidObject)?;
    if flags & REGISTER != 0 {
        add_instance(&object, class, with(|runtime| runtime.memory().long(pointer)));
        return Ok(0);
    }
    let Some(instance) = find_instance(&object, class) else {
        return number(FAILURE);
    };
    with(|runtime| runtime.memory().set_long(pointer, instance));
    Ok(0)
}

fn class_information(arguments: &mut Arguments) -> Result<u64> {
    const GET: u32 = 0;
    const ADD: u32 = 1;
    const SET_MISSING: u32 = 3;
    let (object, kind, index, address) = (
        arguments.long(),
        arguments.long(),
        arguments.long(),
        arguments.long(),
    );
    let object = find(object).ok_or(Error::InvalidObject)?;
    match kind {
        ADD => object.add_class_name(value::load(address).string()?),
        SET_MISSING => object.set_call_missing(true),
        GET => {
            let names = object.class_names();
            let Some(name) = names.get(index as usize) else {
                return number(FAILURE);
            };
            value::assign(address, &name.clone().into());
        }
        _ => return number(NOT_IMPLEMENTED),
    }
    Ok(0)
}

fn reserved(arguments: &mut Arguments) -> Result<u64> {
    arguments.long();
    number(NOT_IMPLEMENTED)
}

const METHODS: &[HostFunction] = &[
    |a| {
        add_reference(a.long());
        Ok(1)
    },
    |a| {
        release(a.long());
        Ok(0)
    },
    |a| call_function(a, Target::by_name),
    |a| call_function(a, Target::by_number),
    |a| get_property(a, Target::by_name),
    |a| get_property(a, Target::by_number),
    |a| set_property(a, Target::by_name),
    |a| set_property(a, Target::by_number),
    // GetCount
    |a| {
        let (object, result, name, _, _) = (a.long(), a.long(), a.long(), a.long(), a.long());
        let target = Target::new(object, 0, (name != 0).then(|| value::wide(name)))?;
        answer(target.resolve().and_then(|object| count_members(result, object)))
    },
    |a| {
        let (object, result, number, _) = (a.long(), a.long(), a.int(), a.long());
        let target = Target::new(object, 0, Some(number.to_string().into()))?;
        answer(target.resolve().and_then(|object| count_members(result, object)))
    },
    set_by_string,
    enumerate,
    |a| delete(a, Target::by_name),
    |a| delete(a, Target::by_number),
    |a| invalidate(a, Target::by_name),
    |a| invalidate(a, Target::by_number),
    |a| is_valid(a, Target::by_name),
    |a| is_valid(a, Target::by_number),
    |a| create_object(a, Target::by_name),
    |a| create_object(a, Target::by_number),
    reserved,
    |a| is_instance_of(a, Target::by_name),
    |a| is_instance_of(a, Target::by_number),
    |a| change(a, Target::by_name),
    |a| change(a, Target::by_number),
    native_instance,
    class_information,
    reserved,
    reserved,
];
