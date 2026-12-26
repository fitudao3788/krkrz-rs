//! `RegExp` クラス。

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

use fancy_regex::Regex;

use crate::{Call, ClassBuilder, Error, Native, Object, Result, Str, Value, object::call_value};

#[derive(Default)]
pub struct RegExp {
    regex: RefCell<Option<Rc<Regex>>>,
    is_global: Cell<bool>,
    start: Cell<usize>,
    last: RefCell<LastMatch>,
}

#[derive(Default, Clone)]
struct LastMatch {
    matches: Value,
    input: Value,
    index: usize,
    last_index: usize,
    last_match: Value,
    last_paren: Value,
    left: Value,
    right: Value,
}

impl Native for RegExp {}

thread_local! {
    static LAST: RefCell<Value> = const { RefCell::new(Value::Void) };
}

/// 一致した範囲。位置は UTF-16 の単位。
type Groups = Vec<Option<Range<usize>>>;

/// 照合用の UTF-8 の文字列と、元の位置との対応。
struct Subject {
    text: String,
    /// UTF-8 の位置から UTF-16 の位置への対応。
    offsets: Vec<usize>,
}

impl Subject {
    fn new(units: &[u16]) -> Self {
        let mut text = String::with_capacity(units.len() * 3);
        let mut offsets = Vec::with_capacity(units.len() * 3 + 1);
        let mut at = 0;
        for character in char::decode_utf16(units.iter().copied()) {
            let character = character.unwrap_or(char::REPLACEMENT_CHARACTER);
            text.push(character);
            offsets.resize(text.len(), at);
            at += character.len_utf16();
        }
        offsets.push(at);
        Self { text, offsets }
    }
}

impl RegExp {
    fn compile(&self, pattern: &Str, flags: &str) -> Result<()> {
        let options = if flags.contains('i') { "(?i)" } else { "" };
        let pattern = format!("{options}{pattern}");
        let regex =
            Regex::new(&pattern).map_err(|error| Error::message(format!("正規表現が不正です: {error}")))?;
        self.regex.replace(Some(Rc::new(regex)));
        self.is_global.set(flags.contains('g'));
        Ok(())
    }

    /// 空ではない最初の一致を探す。
    fn search(&self, units: &[u16]) -> Result<Option<Groups>> {
        let Some(regex) = self.regex.borrow().clone() else {
            return Ok(None);
        };
        let subject = Subject::new(units);
        for captures in regex.captures_iter(&subject.text) {
            let captures =
                captures.map_err(|error| Error::message(format!("正規表現の照合に失敗しました: {error}")))?;
            if captures.get(0).is_none_or(|whole| whole.start() == whole.end()) {
                continue;
            }
            let convert = |group: Option<fancy_regex::Match>| {
                group.map(|group| subject.offsets[group.start()]..subject.offsets[group.end()])
            };
            return Ok(Some(captures.iter().map(convert).collect()));
        }
        Ok(None)
    }

    fn groups_to_array(units: &[u16], groups: &Groups) -> Value {
        let text = |group: &Option<Range<usize>>| {
            Str::from_units(group.clone().map_or(&[][..], |range| &units[range])).into()
        };
        Object::array(groups.iter().map(text).collect()).into()
    }

    fn find(&self, text: &Str) -> Result<Option<Groups>> {
        match text.units().get(self.start.get()..) {
            Some(rest) if !rest.is_empty() => self.search(rest),
            _ => Ok(None),
        }
    }

    fn execute(&self, text: &Str) -> Result<bool> {
        let start = self.start.get();
        let found = self.find(text)?;
        let units = text.units();
        let slice =
            |range: Range<usize>| -> Value { Str::from_units(units.get(range).unwrap_or_default()).into() };
        let mut last = LastMatch {
            input: text.clone().into(),
            ..Default::default()
        };
        if let Some(groups) = &found {
            let shifted: Groups = groups
                .iter()
                .map(|group| group.clone().map(|range| range.start + start..range.end + start))
                .collect();
            let whole = shifted[0].clone().unwrap_or(start..start);
            let end = shifted
                .iter()
                .flatten()
                .map(|range| range.end)
                .max()
                .unwrap_or(start);
            last.matches = Self::groups_to_array(units, &shifted);
            // 原作はバイト単位の位置を足しているため、2 倍になる。
            last.index = start + (whole.start - start) * 2;
            last.last_index = end;
            last.left = slice(0..whole.start);
            last.right = slice(end..units.len());
            last.last_paren = slice(shifted.last().cloned().flatten().unwrap_or(0..0));
            last.last_match = slice(whole);
            if self.is_global.get() {
                self.start.set(end);
            }
        } else {
            last.matches = Object::array(Vec::new()).into();
            last.index = start;
            last.last_index = start;
            last.last_match = Str::empty().into();
            last.last_paren = Str::empty().into();
            last.left = slice(0..start.min(units.len()));
        }
        self.last.replace(last);
        Ok(found.is_some())
    }

    fn replace(&self, text: &Str, replacement: &Value, this: &Object) -> Result<Str> {
        let mut rest = text.units();
        let mut output = Vec::new();
        while let Some(groups) = self.search(rest)? {
            let whole = groups[0].clone().unwrap_or(0..0);
            output.extend(&rest[..whole.start]);
            if replacement.as_object().is_some() {
                let matches = Self::groups_to_array(rest, &groups);
                output.extend(call_value(replacement, Some(this), &[matches])?.string()?.units());
            } else {
                output.extend(replacement.string()?.units());
            }
            rest = &rest[whole.end..];
            if !self.is_global.get() || rest.is_empty() {
                break;
            }
        }
        output.extend(rest);
        Ok(Str::from_units(output))
    }

    pub fn split(&self, text: &Str, purges_empty: bool) -> Result<Vec<Value>> {
        let mut rest = text.units();
        let mut parts = Vec::new();
        while let Some(groups) = self.search(rest)? {
            let whole = groups[0].clone().unwrap_or(0..0);
            if !purges_empty || whole.start > 0 {
                parts.push(Str::from_units(&rest[..whole.start]).into());
            }
            rest = &rest[whole.end..];
        }
        if !purges_empty || !rest.is_empty() || parts.is_empty() {
            parts.push(Str::from_units(rest).into());
        }
        Ok(parts)
    }
}

fn this(call: &Call) -> Result<Rc<RegExp>> {
    call.native::<RegExp>()
}

fn compile(call: &Call) -> Result<Value> {
    call.require(1)?;
    this(call)?.compile(&call.arg(0).string()?, &call.arg(1).string()?.to_string())?;
    Ok(Value::Void)
}

/// 字句解析が作る `//フラグ/パターン` を解釈する。
fn compile_literal(call: &Call) -> Result<Value> {
    let text = call.arg(0).string()?;
    let rest = text.units().get(2..).unwrap_or_default();
    let slash = rest
        .iter()
        .position(|&unit| unit == 0x2f)
        .ok_or(Error::InvalidParameter)?;
    let flags = Str::from_units(&rest[..slash]).to_string();
    this(call)?.compile(&Str::from_units(&rest[slash + 1..]), &flags)?;
    Ok(Value::Void)
}

fn execute(call: &Call) -> Result<bool> {
    call.require(1)?;
    let matched = this(call)?.execute(&call.arg(0).string()?)?;
    LAST.replace(call.this()?.clone().into());
    Ok(matched)
}

pub fn register(global: &Object) {
    ClassBuilder::new("RegExp", |this| this.attach(Rc::new(RegExp::default())))
        .constructor(|call| {
            if call.args.is_empty() {
                Ok(Value::Void)
            } else {
                compile(call)
            }
        })
        .method("compile", compile)
        .method("_compile", compile_literal)
        .method("test", |call| Ok(execute(call)?.into()))
        .method("exec", |call| {
            execute(call)?;
            Ok(this(call)?.last.borrow().matches.clone())
        })
        .method("match", |call| {
            call.require(1)?;
            let this = this(call)?;
            let text = call.arg(0).string()?;
            let rest = text.units().get(this.start.get()..).unwrap_or_default();
            let groups = this.find(&text)?.unwrap_or_default();
            Ok(RegExp::groups_to_array(rest, &groups))
        })
        .method("replace", |call| {
            call.require(2)?;
            Ok(this(call)?
                .replace(&call.arg(0).string()?, call.arg(1), call.this()?)?
                .into())
        })
        .method("split", |call| {
            call.require(1)?;
            Ok(Object::array(this(call)?.split(&call.arg(0).string()?, call.arg(2).truthy())?).into())
        })
        .getter("matches", |call| Ok(this(call)?.last.borrow().matches.clone()))
        .property(
            "start",
            |call| Ok(this(call)?.start.get().into()),
            |call| {
                this(call)?.start.set(call.arg(0).int()?.max(0) as usize);
                Ok(Value::Void)
            },
        )
        .getter("index", |call| Ok(this(call)?.last.borrow().index.into()))
        .getter("lastIndex", |call| {
            Ok(this(call)?.last.borrow().last_index.into())
        })
        .getter("input", |call| Ok(this(call)?.last.borrow().input.clone()))
        .getter("lastMatch", |call| {
            Ok(this(call)?.last.borrow().last_match.clone())
        })
        .getter("lastParen", |call| {
            Ok(this(call)?.last.borrow().last_paren.clone())
        })
        .getter("leftContext", |call| Ok(this(call)?.last.borrow().left.clone()))
        .getter("rightContext", |call| Ok(this(call)?.last.borrow().right.clone()))
        .static_property("last", |_| Ok(LAST.with_borrow(Clone::clone)), None)
        .register(global);
}
