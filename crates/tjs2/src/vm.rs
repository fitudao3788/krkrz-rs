//! 命令列の実行。

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use smallvec::SmallVec;

use crate::{
    Error, Object, Result, Str, Value,
    code::{Code, CodeKind},
    object::{call_value, flag, in_scope},
    opcode::*,
    runtime, string_methods,
};

type Args = SmallVec<[Value; 8]>;

const THIS: i32 = -1;
/// `this`、`global` の順に探すことを表すレジスター。
const SCOPE: i32 = -2;
const FIRST_VARIABLE: i32 = -3;
const DEPTH_LIMIT: usize = 1200;

thread_local! {
    /// ネイティブの関数が書き換えた引数の番号と値。
    static CHANGED_ARGUMENTS: RefCell<Vec<(usize, Value)>> = const { RefCell::new(Vec::new()) };
    static HAS_CHANGED: Cell<bool> = const { Cell::new(false) };
}

/// 呼び出し中のメソッドの引数に渡された変数に、値を入れる。
pub fn set_argument(index: usize, value: Value) {
    CHANGED_ARGUMENTS.with_borrow_mut(|changed| changed.push((index, value)));
    HAS_CHANGED.set(true);
}

pub fn call(object: &Object, code: &Rc<Code>, args: &[Value], this: Option<&Object>) -> Result<Value> {
    call_from(object, code, 0, args, this)
}

/// 命令列の `start` から実行する。
pub fn call_from(
    object: &Object,
    code: &Rc<Code>,
    start: usize,
    args: &[Value],
    this: Option<&Object>,
) -> Result<Value> {
    let global;
    let this = if code.kind == CodeKind::TopLevel && this.is_none() {
        global = runtime::global();
        Some(&global)
    } else {
        this
    };
    let _depth = runtime::enter_call(code, DEPTH_LIMIT)?;
    let mut frame = Frame::new(object.clone(), code, args, this);
    frame.run(start)
}

struct Frame<'a> {
    code: &'a Code,
    /// 実行している関数やクラス自身。
    owner: Object,
    registers: SmallVec<[Value; 20]>,
    /// 0 番のレジスターの位置。
    base: i32,
    args: &'a [Value],
    this: Option<&'a Object>,
    /// 直前の比較や判定の結果。
    condition: bool,
    result: Value,
    /// `catch` の位置と、例外を入れるレジスター。
    handlers: SmallVec<[(usize, i32); 2]>,
}

impl<'a> Frame<'a> {
    fn new(owner: Object, code: &'a Rc<Code>, args: &'a [Value], this: Option<&'a Object>) -> Self {
        let mut registers = SmallVec::new();
        let base = code
            .variables
            .max(2 + code.args + usize::from(code.rest_arg.is_some()));
        // コンパイル済みのクラスには、使う数を 1 つ少なく記録しているものがある。
        registers.resize(base + code.frames + 1, Value::Void);
        let mut frame = Self {
            code,
            owner,
            registers,
            base: base as i32,
            args,
            this,
            condition: false,
            result: Value::Void,
            handlers: SmallVec::new(),
        };
        if let Some(this) = this {
            frame.set(THIS, this.clone().into());
        }
        for (index, value) in args.iter().take(code.args).enumerate() {
            frame.set(FIRST_VARIABLE - index as i32, value.clone());
        }
        if let Some(rest) = code.rest_arg {
            let items = args.get(rest..).unwrap_or_default().to_vec();
            frame.set(FIRST_VARIABLE - rest as i32, Object::array(items).into());
        }
        frame
    }

    fn index(&self, register: i32) -> usize {
        (self.base + register) as usize
    }

    fn get(&self, register: i32) -> &Value {
        &self.registers[self.index(register)]
    }

    fn get_mut(&mut self, register: i32) -> &mut Value {
        let index = self.index(register);
        &mut self.registers[index]
    }

    fn set(&mut self, register: i32, value: Value) {
        *self.get_mut(register) = value;
    }

    /// 0 番のレジスターは常に `void` なので、結果を捨てることを表す。
    fn store(&mut self, register: i32, value: Value) {
        if register != 0 {
            self.set(register, value);
        }
    }

    fn word(&self, at: usize) -> i32 {
        self.code.code[at]
    }

    fn name(&self, index: i32) -> Result<Str> {
        match &self.code.data[index as usize] {
            Value::String(name) => Ok(name.clone()),
            value => value.string(),
        }
    }

    fn run(&mut self, start: usize) -> Result<Value> {
        let mut at = start;
        loop {
            match self.step(&mut at) {
                Ok(true) => {}
                Ok(false) => return Ok(std::mem::take(&mut self.result)),
                Err(error) => {
                    let error = error.traced(|| self.code.describe(at));
                    let Some((target, register)) = self.handlers.pop() else {
                        return Err(error);
                    };
                    let value = error.into_value();
                    self.store(register, value);
                    at = target;
                }
            }
        }
    }

    fn jump(&self, at: usize) -> usize {
        (at as i64 + i64::from(self.word(at + 1))) as usize
    }

    /// 1 命令を実行する。関数を抜けるときは `false`。
    fn step(&mut self, at: &mut usize) -> Result<bool> {
        let ip = *at;
        let operand = |index: usize| self.code.code[ip + index];
        let length = match operand(0) {
            NOP | DEBUGGER => 1,
            CONST => {
                self.set(operand(1), self.code.data[operand(2) as usize].clone());
                3
            }
            CP => {
                let value = self.get(operand(2)).clone();
                self.set(operand(1), value);
                3
            }
            CL => {
                self.set(operand(1), Value::Void);
                2
            }
            CCL => {
                for register in operand(1)..operand(1) + operand(2) {
                    self.set(register, Value::Void);
                }
                3
            }
            TT => {
                self.condition = self.get(operand(1)).truthy();
                2
            }
            TF => {
                self.condition = !self.get(operand(1)).truthy();
                2
            }
            CEQ => {
                self.condition = self.get(operand(1)).equals(self.get(operand(2)));
                3
            }
            CDEQ => {
                self.condition = self.get(operand(1)).identical(self.get(operand(2)));
                3
            }
            CLT => {
                self.condition = self
                    .get(operand(1))
                    .compare(self.get(operand(2)))?
                    .is_some_and(|order| order.is_lt());
                3
            }
            CGT => {
                self.condition = self
                    .get(operand(1))
                    .compare(self.get(operand(2)))?
                    .is_some_and(|order| order.is_gt());
                3
            }
            SETF => {
                self.set(operand(1), self.condition.into());
                2
            }
            SETNF => {
                self.set(operand(1), (!self.condition).into());
                2
            }
            LNOT => {
                self.replace(operand(1), |value| Ok((!value.truthy()).into()))?;
                2
            }
            NF => {
                self.condition = !self.condition;
                1
            }
            JF if self.condition => {
                *at = self.jump(ip);
                return Ok(true);
            }
            JNF if !self.condition => {
                *at = self.jump(ip);
                return Ok(true);
            }
            JF | JNF => 2,
            JMP => {
                *at = self.jump(ip);
                return Ok(true);
            }
            code @ (INC | DEC) => {
                let register = operand(1);
                let delta = if code == INC { 1 } else { -1 };
                if let Value::Integer(value) = self.get_mut(register) {
                    *value = value.wrapping_add(delta);
                } else {
                    self.replace(register, |value| value.number()?.add(&Value::Integer(delta)))?;
                }
                2
            }
            code @ (INCP | DECP) => {
                let delta = Value::Integer(if code == INCP { 1 } else { -1 });
                self.modify_property(operand(1), operand(2), |value| value.number()?.add(&delta))?;
                3
            }
            code @ (INCPD..=INCPI | DECPD..=DECPI) => {
                let delta = Value::Integer(if code < DEC { 1 } else { -1 });
                let direct = code == INCPD || code == DECPD;
                self.modify_member(operand(1), operand(2), operand(3), direct, |value| {
                    value.number()?.add(&delta)
                })?;
                4
            }
            code @ LOR..=MULP => self.binary(code, ip)?,
            BNOT => {
                self.replace(operand(1), |value| Ok(Value::Integer(!value.int()?)))?;
                2
            }
            TYPEOF => {
                self.replace(operand(1), |value| Ok(value.type_name().into()))?;
                2
            }
            code @ (TYPEOFD | TYPEOFI) => {
                let value = self.type_of_member(operand(2), operand(3), code == TYPEOFD)?;
                self.store(operand(1), value.into());
                4
            }
            code @ (EVAL | EEXP) => {
                let source = self.get(operand(1)).string()?;
                if code == EVAL {
                    let value = runtime::evaluate(&source, "(eval)", self.this)?;
                    self.set(operand(1), value);
                } else {
                    runtime::evaluate(&source, "(eval)", self.this)?;
                }
                2
            }
            CHKINS => {
                let class = self.get(operand(2)).string()?;
                self.replace(operand(1), |value| Ok(value.is_instance_of(&class).into()))?;
                3
            }
            ASC => {
                self.replace(operand(1), |value| {
                    Ok(value.string()?.units().first().copied().unwrap_or(0).into())
                })?;
                2
            }
            CHR => {
                self.replace(operand(1), |value| {
                    let unit = value.int()? as u16;
                    Ok(if unit == 0 {
                        Str::empty()
                    } else {
                        Str::from_units(vec![unit])
                    }
                    .into())
                })?;
                2
            }
            NUM => {
                self.replace(operand(1), Value::number)?;
                2
            }
            CHS => {
                self.replace(operand(1), Value::negate)?;
                2
            }
            INV => {
                let object = self.get(operand(1)).as_object().cloned();
                let done = object.map_or(Ok(false), |object| object.invalidate())?;
                self.set(operand(1), done.into());
                2
            }
            CHKINV => {
                self.replace(operand(1), |value| {
                    Ok(value.as_object().is_none_or(Object::is_valid).into())
                })?;
                2
            }
            INT => {
                self.replace(operand(1), |value| Ok(Value::Integer(value.int()?)))?;
                2
            }
            REAL => {
                self.replace(operand(1), |value| Ok(Value::Real(value.real()?)))?;
                2
            }
            STR => {
                self.replace(operand(1), |value| Ok(Value::String(value.string()?)))?;
                2
            }
            OCTET => {
                self.replace(operand(1), |value| match value {
                    Value::Void => Ok(Value::Octet(Rc::new([]))),
                    Value::Octet(_) => Ok(value.clone()),
                    _ => Err(Error::message(format!(
                        "{} から Octet へ型を変換できません",
                        value.type_name()
                    ))),
                })?;
                2
            }
            code @ (CALL | NEW) => {
                let (args, length) = self.arguments(ip + 3)?;
                let args = self.args_slice(&args);
                let function = self.get(operand(2));
                let value = if code == NEW {
                    function.object()?.create(args)
                } else {
                    function.object()?;
                    call_value(function, self.this, args)
                };
                let value = value.map_err(|error| error.with_member(|| "(式)".into()))?;
                self.store(operand(1), value);
                3 + length
            }
            code @ (CALLD | CALLI) => {
                let (args, length) = self.arguments(ip + 4)?;
                let value =
                    self.call_member(operand(2), operand(3), code == CALLD, self.args_slice(&args))?;
                if HAS_CHANGED.take() {
                    self.store_changed_arguments(ip + 4);
                }
                self.store(operand(1), value);
                4 + length
            }
            code @ (GPD | GPDS) => {
                let flags = if code == GPDS { flag::IGNORE_PROPERTY } else { 0 };
                let value = self.get_direct(operand(2), operand(3), flags).map_err(|error| {
                    error.with_member(|| self.name(operand(3)).unwrap_or_else(|_| Str::empty()).to_string())
                })?;
                self.set(operand(1), value);
                4
            }
            code @ (GPI | GPIS) => {
                let flags = if code == GPIS { flag::IGNORE_PROPERTY } else { 0 };
                let value = self
                    .get_indirect(operand(2), operand(3), flags)
                    .map_err(|error| error.with_member(|| self.get(operand(3)).to_display()))?;
                self.set(operand(1), value);
                4
            }
            code @ (SPD | SPDE | SPDEH | SPDS) => {
                let flags = match code {
                    SPD => 0,
                    SPDE => flag::ENSURE,
                    SPDEH => flag::ENSURE | flag::HIDDEN,
                    _ => flag::ENSURE | flag::IGNORE_PROPERTY,
                };
                let value = self.get(operand(3)).clone();
                self.set_member(operand(1), operand(2), true, value, flags)?;
                4
            }
            code @ (SPI | SPIE | SPIS) => {
                let flags = match code {
                    SPI => 0,
                    SPIE => flag::ENSURE,
                    _ => flag::ENSURE | flag::IGNORE_PROPERTY,
                };
                let value = self.get(operand(3)).clone();
                self.set_member(operand(1), operand(2), false, value, flags)?;
                4
            }
            SETP => {
                let (object, this) = self.property(operand(1))?;
                let value = self.get(operand(2)).clone();
                object.write_property(value, this.as_ref())?;
                3
            }
            GETP => {
                let (object, this) = self.property(operand(2))?;
                let value = object.read_property(this.as_ref())?;
                self.set(operand(1), value);
                3
            }
            code @ (DELD | DELI) => {
                let deleted = self.delete_member(operand(2), operand(3), code == DELD)?;
                self.store(operand(1), deleted.into());
                4
            }
            SRV => {
                self.result = self.get(operand(1)).clone();
                2
            }
            RET => return Ok(false),
            ENTRY => {
                self.handlers.push((self.jump(ip), operand(2)));
                3
            }
            EXTRY => {
                self.handlers.pop();
                1
            }
            THROW => return Err(Error::thrown(self.get(operand(1)).clone())),
            CHGTHIS => {
                let this = self.get(operand(2)).as_object().cloned();
                match self.get_mut(operand(1)) {
                    Value::Object(_, bound) => *bound = this,
                    value => {
                        value.object()?;
                    }
                }
                3
            }
            GLOBAL => {
                self.set(operand(1), runtime::global().into());
                2
            }
            ADDCI => {
                let name = self.get(operand(1)).object().ok().cloned();
                if let Some(object) = name {
                    object.add_class_name(self.get(operand(2)).string()?);
                }
                3
            }
            REGMEMBER => {
                if let Some(this) = self.this {
                    self.owner.register_members(this);
                }
                1
            }
            code => return Err(Error::message(format!("不明な命令です ({code})"))),
        };
        *at = ip + length;
        Ok(true)
    }

    fn replace(&mut self, register: i32, operation: impl FnOnce(&Value) -> Result<Value>) -> Result<()> {
        let value = operation(self.get(register))?;
        self.set(register, value);
        Ok(())
    }

    fn binary(&mut self, code: i32, ip: usize) -> Result<usize> {
        let operand = |index: usize| self.code.code[ip + index];
        let base = (code - LOR) / 4 * 4 + LOR;
        match code - base {
            0 => {
                let value = operate(base, self.get(operand(1)), self.get(operand(2)))?;
                self.set(operand(1), value);
                Ok(3)
            }
            3 => {
                let right = self.get(operand(3)).clone();
                self.modify_property(operand(1), operand(2), |left| operate(base, left, &right))?;
                Ok(4)
            }
            form => {
                let right = self.get(operand(4)).clone();
                self.modify_member(operand(1), operand(2), operand(3), form == 1, |left| {
                    operate(base, left, &right)
                })?;
                Ok(5)
            }
        }
    }

    /// 引数と、引数に使われている命令の長さ。呼び出し元の引数をそのまま渡すときは `None`。
    fn arguments(&self, at: usize) -> Result<(Option<Args>, usize)> {
        match self.word(at) {
            -1 => Ok((None, 1)),
            -2 => {
                let count = self.word(at + 1) as usize;
                let mut args = Args::new();
                for index in 0..count {
                    let register = self.word(at + 3 + index * 2);
                    match self.word(at + 2 + index * 2) {
                        0 => args.push(self.get(register).clone()),
                        1 => match self.get(register).object()?.items() {
                            Some(items) => args.extend(items.borrow().iter().cloned()),
                            None => return Err(Error::message("引数に展開できるのは配列だけです")),
                        },
                        _ => {
                            args.extend(
                                self.args
                                    .get(self.code.unnamed_rest..)
                                    .unwrap_or_default()
                                    .iter()
                                    .cloned(),
                            );
                        }
                    }
                }
                Ok((Some(args), 2 + count * 2))
            }
            count => {
                let registers = &self.code.code[at + 1..at + 1 + count as usize];
                let args = registers
                    .iter()
                    .map(|&register| self.get(register).clone())
                    .collect();
                Ok((Some(args), 1 + count as usize))
            }
        }
    }

    #[cold]
    fn store_changed_arguments(&mut self, at: usize) {
        let count = usize::try_from(self.code.code[at]).unwrap_or(0);
        for (index, value) in CHANGED_ARGUMENTS
            .take()
            .into_iter()
            .filter(|(index, _)| *index < count)
        {
            self.set(self.code.code[at + 1 + index], value);
        }
    }

    fn args_slice<'b>(&'b self, args: &'b Option<Args>) -> &'b [Value] {
        args.as_deref().unwrap_or(self.args)
    }

    /// `register` が指すオブジェクトに対して、メンバーの操作をする。
    fn on_object<T>(&self, register: i32, operation: impl Fn(&Object, &Object) -> Result<T>) -> Result<T> {
        if register == SCOPE {
            in_scope(self.this, operation)
        } else {
            match self.get(register) {
                Value::Object(Some(object), bound) => {
                    operation(object, bound.as_ref().or(self.this).unwrap_or(object))
                }
                value => value.object().and(Err(Error::InvalidType)),
            }
        }
    }

    fn get_direct(&self, object: i32, name: i32, flags: u32) -> Result<Value> {
        let name = self.name(name)?;
        self.get_named(object, &name, flags)
    }

    fn get_named(&self, object: i32, name: &Str, flags: u32) -> Result<Value> {
        if object != SCOPE {
            match self.get(object) {
                Value::String(text) => return string_methods::string_member(text, name),
                Value::Octet(octet) => return string_methods::octet_member(octet, name),
                _ => {}
            }
        }
        self.on_object(object, |object, this| object.get_member(name, flags, this))
    }

    fn get_indirect(&self, object: i32, name: i32, flags: u32) -> Result<Value> {
        if let Value::Integer(index) = *self.get(name)
            && object != SCOPE
        {
            return match self.get(object) {
                Value::String(text) => string_methods::character(text, index),
                Value::Octet(octet) => string_methods::octet_byte(octet, index),
                _ => {
                    let read = |object: &Object, this: &Object| object.get_index(index, flags, this);
                    self.on_object(object, read)
                }
            };
        }
        let name = self.get(name).string()?;
        self.get_named(object, &name, flags)
    }

    fn set_member(&self, object: i32, name: i32, direct: bool, value: Value, flags: u32) -> Result<()> {
        if !direct && let Value::Integer(index) = *self.get(name) {
            let write = |object: &Object, this: &Object| object.set_index(index, value.clone(), flags, this);
            return self
                .on_object(object, write)
                .map_err(|error| error.with_member(|| index.to_string()));
        }
        let name = if direct {
            self.name(name)?
        } else {
            self.get(name).string()?
        };
        let write = |object: &Object, this: &Object| object.set_member(&name, value.clone(), flags, this);
        self.on_object(object, write)
            .map_err(|error| error.with_member(|| name.to_string()))
    }

    fn modify_member(
        &mut self,
        result: i32,
        object: i32,
        name: i32,
        direct: bool,
        operation: impl Fn(&Value) -> Result<Value>,
    ) -> Result<()> {
        let name = if direct {
            self.name(name)?
        } else {
            self.get(name).string()?
        };
        let value = self.on_object(object, |object, this| {
            let value = operation(&object.get_member(&name, 0, this)?)?;
            let flags = if object.is_dictionary() { flag::ENSURE } else { 0 };
            object.set_member(&name, value.clone(), flags, this)?;
            Ok(value)
        });
        let value = value.map_err(|error| error.with_member(|| name.to_string()))?;
        self.store(result, value);
        Ok(())
    }

    fn property(&self, register: i32) -> Result<(Object, Option<Object>)> {
        let value = self.get(register);
        let object = value.object()?.clone();
        let Value::Object(_, bound) = value else {
            unreachable!()
        };
        Ok((object, bound.clone().or_else(|| self.this.cloned())))
    }

    fn modify_property(
        &mut self,
        result: i32,
        register: i32,
        operation: impl FnOnce(&Value) -> Result<Value>,
    ) -> Result<()> {
        let (object, this) = self.property(register)?;
        let value = operation(&object.read_property(this.as_ref())?)?;
        object.write_property(value.clone(), this.as_ref())?;
        self.store(result, value);
        Ok(())
    }

    fn type_of_member(&self, object: i32, name: i32, direct: bool) -> Result<&'static str> {
        let value = if direct {
            self.get_direct(object, name, flag::MUST_EXIST)
        } else {
            self.get_indirect(object, name, flag::MUST_EXIST)
        };
        match value {
            Ok(value) => Ok(value.type_name()),
            Err(Error::MemberNotFound) => Ok("undefined"),
            Err(error) => Err(error),
        }
    }

    fn call_member(&self, object: i32, name: i32, direct: bool, args: &[Value]) -> Result<Value> {
        let name = if direct {
            self.name(name)?
        } else {
            self.get(name).string()?
        };
        if object != SCOPE {
            match self.get(object) {
                Value::String(text) => return string_methods::call_string(text, &name, args),
                Value::Octet(octet) => return string_methods::call_octet(octet, &name, args),
                _ => {}
            }
        }
        self.on_object(object, |object, this| object.call_member(&name, args, this))
            .map_err(|error| error.with_member(|| name.to_string()))
    }

    fn delete_member(&self, object: i32, name: i32, direct: bool) -> Result<bool> {
        let name = if direct {
            self.name(name)?
        } else {
            self.get(name).string()?
        };
        if object != SCOPE && self.get(object).as_object().is_none() {
            return Ok(false);
        }
        self.on_object(object, |object, _| object.delete_member(&name))
            .map_err(|error| error.with_member(|| name.to_string()))
    }
}

fn operate(code: i32, left: &Value, right: &Value) -> Result<Value> {
    let shift = || right.int().map(|count| count as u32 & 63);
    Ok(match code {
        LOR => (left.truthy() || right.truthy()).into(),
        LAND => (left.truthy() && right.truthy()).into(),
        BOR => Value::Integer(left.int()? | right.int()?),
        BXOR => Value::Integer(left.int()? ^ right.int()?),
        BAND => Value::Integer(left.int()? & right.int()?),
        SAR => Value::Integer(left.int()? >> shift()?),
        SAL => Value::Integer(left.int()? << shift()?),
        SR => Value::Integer((left.int()? as u64 >> shift()?) as i64),
        ADD => left.add(right)?,
        SUB => left.subtract(right)?,
        MOD => left.remainder(right)?,
        DIV => left.divide(right)?,
        IDIV => left.integer_divide(right)?,
        _ => left.multiply(right)?,
    })
}
