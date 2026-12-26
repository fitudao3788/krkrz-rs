//! `KAGParserEx.dll`。KAG のシナリオをタグに分ける。

mod arguments;
mod save;
mod scenario;
mod tag;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Str, Value, WeakObject};

use self::{
    arguments::Arguments,
    scenario::{Cache, Scenario, page_name},
    tag::Step,
};
use crate::{engine::engine, storage::file_name};

const COMMENT: u16 = b';' as u16;
const LABEL: u16 = b'*' as u16;

fn syntax_error() -> Error {
    Error::message("タグの書き方が正しくありません")
}

/// 場合分けのうち、実行するところかどうか。
#[derive(Clone, Default)]
struct Conditions {
    level: i64,
    /// 実行しない範囲が始まった深さ。
    excluded: Option<i64>,
    excluded_stack: Vec<Option<i64>>,
    /// その深さで、もう実行したところがあるか。
    executed_stack: Vec<bool>,
}

impl Conditions {
    fn choose(&mut self, holds: bool) {
        if let Some(executed) = self.executed_stack.last_mut() {
            *executed = holds;
        }
        self.excluded = (!holds).then_some(self.level);
    }
}

/// `call` から戻る場所。
#[derive(Clone)]
struct CallSite {
    storage: String,
    label: Str,
    /// ラベルからの行数。
    offset: usize,
    original_line: Str,
    line: Str,
    position: usize,
    uses_buffer: bool,
    macro_base: usize,
    macro_depth: usize,
    conditions: Conditions,
}

#[derive(Clone, Default)]
struct State {
    scenario: Option<Rc<Scenario>>,
    storage: String,
    line_number: usize,
    position: usize,
    line: Str,
    /// `line` が、マクロなどを展開したものかどうか。
    uses_buffer: bool,
    label: Str,
    page: Str,
    calls: Vec<CallSite>,
    macro_arguments: Vec<Arguments>,
    /// 今のシナリオに入ったときの `macro_arguments` の数。
    macro_base: usize,
    conditions: Conditions,
    /// 記録中のマクロの名前と内容。
    recording: Option<(Str, Vec<u16>)>,
}

impl State {
    fn reset_conditions(&mut self) {
        self.recording = None;
        self.conditions = Conditions::default();
        self.macro_arguments.truncate(self.macro_base);
    }

    fn rewind(&mut self) {
        self.line_number = 0;
        self.position = 0;
        self.uses_buffer = false;
        self.reset_conditions();
    }

    fn original_line(&self) -> Str {
        let line = self
            .scenario
            .as_ref()
            .and_then(|scenario| scenario.lines.get(self.line_number));
        line.cloned().unwrap_or_default()
    }
}

struct Parser {
    owner: RefCell<Option<WeakObject>>,
    macros: Object,
    parameter_macros: Object,
    state: RefCell<State>,
    interrupted: Cell<bool>,
    ignores_cr: Cell<bool>,
    processes_special_tags: Cell<bool>,
    multi_line_tags: Cell<bool>,
    debug_level: Cell<i64>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

impl Native for Parser {
    fn invalidate(&self) {
        self.owner.replace(None);
        self.state.take();
    }
}

fn erase(macros: &Object, name: &Str) -> Result<()> {
    if macros.delete_member(name)? {
        Ok(())
    } else {
        Err(Error::message(format!("マクロ {name} はありません")))
    }
}

fn copy_members(source: &Object, target: &Object) {
    target.clear_members();
    for (name, value) in source.members() {
        target.put(name, value, 0);
    }
}

impl Parser {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            owner: RefCell::default(),
            macros: Object::dictionary(),
            parameter_macros: Object::dictionary(),
            state: RefCell::default(),
            interrupted: Cell::new(false),
            ignores_cr: Cell::new(false),
            processes_special_tags: Cell::new(true),
            multi_line_tags: Cell::new(false),
            debug_level: Cell::new(1),
        })
    }

    fn owner(&self) -> Option<Object> {
        self.owner.borrow().as_ref()?.upgrade()
    }

    fn evaluate(&self, expression: &Str) -> Result<Value> {
        krkrz_tjs2::evaluate(expression, "", self.owner().as_ref())
    }

    /// 持ち主にそのメソッドがなければ `None`。
    fn notify(&self, event: &str, args: &[Value]) -> Result<Option<Value>> {
        let Some(owner) = self.owner() else {
            return Ok(None);
        };
        match owner.call_member(&event.into(), args, &owner) {
            Ok(value) => Ok(Some(value)),
            Err(Error::MemberNotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn log(&self, message: &str) {
        if self.debug_level.get() >= 1 {
            engine().log(message);
        }
    }

    fn load(&self, name: &str) -> Result<()> {
        self.state.borrow_mut().reset_conditions();
        let is_same = self.state.borrow().storage == name && self.state.borrow().scenario.is_some();
        if !is_same {
            let replacement = self.notify("onScenarioLoad", &[name.into()])?;
            let scenario = if let Some(Value::String(content)) = replacement {
                Rc::new(Scenario::new(name, content.units())?)
            } else if let Some(scenario) = CACHE.with_borrow_mut(|cache| cache.find(name)) {
                scenario
            } else {
                let bytes = engine().storage.borrow_mut().read(name)?;
                let scenario = Rc::new(Scenario::new(name, &crate::text::decode(&bytes)?)?);
                CACHE.with_borrow_mut(|cache| cache.add(name, &scenario));
                scenario
            };
            let mut state = self.state.borrow_mut();
            state.scenario = Some(scenario);
            name.clone_into(&mut state.storage);
            self.log(&format!("シナリオ {name} を読み込みました"));
        }
        self.state.borrow_mut().rewind();
        self.notify("onScenarioLoaded", &[name.into()])?;
        Ok(())
    }

    fn go_to_label(&self, label: &Str) -> Result<()> {
        if label.is_empty() {
            return Ok(());
        }
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        let scenario = state
            .scenario
            .clone()
            .ok_or_else(|| Error::message("シナリオが読み込まれていません"))?;
        let line = scenario.find(label);
        let line =
            line.ok_or_else(|| Error::message(format!("{} にラベル {label} はありません", state.storage)))?;
        state.label = label.clone();
        state.page = page_name(&scenario.lines[line]).unwrap_or_default();
        state.line_number = line;
        state.position = 0;
        state.uses_buffer = false;
        state.reset_conditions();
        Ok(())
    }

    fn go_to(&self, storage: &Str, label: &Str) -> Result<()> {
        if !storage.is_empty() {
            self.load(&storage.to_string())?;
        }
        self.go_to_label(label)
    }

    fn push_call(&self) {
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        let nearest = state
            .scenario
            .as_ref()
            .and_then(|scenario| scenario.label_before(state.line_number));
        let (label_line, label) = nearest
            .map(|(line, label)| (line, label.clone()))
            .unwrap_or_default();
        state.calls.push(CallSite {
            storage: state.storage.clone(),
            label,
            offset: state.line_number - label_line,
            original_line: state.original_line(),
            line: state.line.clone(),
            position: state.position,
            uses_buffer: state.uses_buffer,
            macro_base: state.macro_base,
            macro_depth: state.macro_arguments.len(),
            conditions: state.conditions.clone(),
        });
        state.macro_base = state.macro_arguments.len();
    }

    fn return_to(&self, storage: &Str, label: &Str) -> Result<()> {
        let site = self.state.borrow().calls.last().cloned();
        let site = site.ok_or_else(|| Error::message("call と return の数が合いません"))?;
        {
            let mut state = self.state.borrow_mut();
            state.macro_base = site.macro_depth;
            state.macro_arguments.truncate(site.macro_depth);
        }
        if !storage.is_empty() || !label.is_empty() {
            self.go_to(storage, label)?;
        } else {
            self.load(&site.storage)?;
            self.go_to_label(&site.label)?;
            let mut state = self.state.borrow_mut();
            state.line_number += site.offset;
            let count = state.scenario.as_ref().map_or(0, |scenario| scenario.lines.len());
            if state.line_number > count || state.original_line() != site.original_line {
                return Err(Error::message("シナリオが変わったため、戻る場所が分かりません"));
            }
            state.line = if site.uses_buffer {
                site.line
            } else {
                site.original_line
            };
            state.uses_buffer = site.uses_buffer;
            state.position = site.position;
            state.conditions = site.conditions;
        }
        {
            let mut state = self.state.borrow_mut();
            state.macro_base = site.macro_base;
            state.calls.pop();
        }
        self.notify("onAfterReturn", &[])?;
        Ok(())
    }

    /// タグや文字のある行まで進む。終わりに達したら偽。
    fn skip_comments_and_labels(&self) -> Result<bool> {
        self.state.borrow_mut().position = 0;
        loop {
            let (Some(scenario), number) = ({
                let state = self.state.borrow();
                (state.scenario.clone(), state.line_number)
            }) else {
                return Ok(false);
            };
            let Some(line) = scenario.lines.get(number) else {
                return Ok(false);
            };
            let is_script = ["[iscript]", "[iscript]\\", "@iscript"]
                .iter()
                .any(|start| line.eq_str(start));
            let first = line.units().first().copied();
            if first == Some(COMMENT) {
                self.state.borrow_mut().line_number += 1;
            } else if first == Some(LABEL) || is_script {
                if self.state.borrow().recording.is_some() {
                    return Err(Error::message("マクロの中に、ラベルやスクリプトは書けません"));
                }
                if is_script {
                    self.run_script(&scenario, number + 1)?;
                } else {
                    self.pass_label(&scenario, number)?;
                }
                self.state.borrow_mut().line_number += 1;
            } else {
                let mut state = self.state.borrow_mut();
                state.line = line.clone();
                state.uses_buffer = false;
                return Ok(true);
            }
        }
    }

    fn pass_label(&self, scenario: &Scenario, number: usize) -> Result<()> {
        let page = page_name(&scenario.lines[number]);
        let label = scenario.label_at(number).cloned().unwrap_or_default();
        {
            let mut state = self.state.borrow_mut();
            state.label = label.clone();
            state.page = page.clone().unwrap_or_default();
        }
        self.notify("onLabel", &[label.into(), page.map_or(Value::Void, Value::from)])?;
        Ok(())
    }

    fn run_script(&self, scenario: &Scenario, start: usize) -> Result<()> {
        let is_end = |line: &Str| {
            ["[endscript]", "[endscript]\\", "@endscript"]
                .iter()
                .any(|end| line.eq_str(end))
        };
        let length = scenario.lines[start..].iter().position(is_end);
        let length = length.ok_or_else(|| Error::message("iscript に対応する endscript がありません"))?;
        self.state.borrow_mut().line_number = start + length;
        if self.state.borrow().conditions.excluded.is_none() {
            let lines = &scenario.lines[start..start + length];
            let script: Vec<u16> = lines
                .iter()
                .flat_map(|line| line.units().iter().copied().chain([13, 10]))
                .collect();
            let name = file_name(&self.state.borrow().storage).to_owned();
            self.notify(
                "onScript",
                &[tag::text(&script).into(), name.into(), (start as i64).into()],
            )?;
        }
        Ok(())
    }

    fn next_tag(&self) -> Result<Value> {
        loop {
            match self.step()? {
                Step::Return(arguments) => return Ok(arguments.to_tag()),
                Step::Continue => {}
                Step::Finished => return Ok(Value::Void),
            }
        }
    }

    fn clear(&self) {
        CACHE.with_borrow_mut(Cache::clear);
        self.state.take();
    }

    fn clear_calls(&self) {
        let mut state = self.state.borrow_mut();
        state.calls.clear();
        state.macro_arguments.clear();
        state.macro_base = 0;
    }

    fn assign(&self, source: &Self) {
        copy_members(&source.macros, &self.macros);
        copy_members(&source.parameter_macros, &self.parameter_macros);
        let state = source.state.borrow().clone();
        self.state.replace(state);
        self.debug_level.set(source.debug_level.get());
        self.ignores_cr.set(source.ignores_cr.get());
    }
}

fn this(call: &Call) -> Result<Rc<Parser>> {
    call.native()
}

macro_rules! commands {
    ($builder:expr, { $($name:literal => $command:expr;)* }) => {
        $builder$(.method($name, |call| {
            let command: fn(&Rc<Parser>, &Call) -> Result<()> = $command;
            command(&this(call)?, call).map(|()| Value::Void)
        }))*
    };
}

macro_rules! getters {
    ($builder:expr, { $($name:literal => $get:expr;)* }) => {
        $builder$(.getter($name, |call| {
            let get: fn(&Parser) -> Value = $get;
            Ok(get(&*this(call)?))
        }))*
    };
}

macro_rules! flags {
    ($builder:expr, { $($name:literal => $field:ident),* $(,)? }) => {
        $builder$(.property(
            $name,
            |call| Ok(this(call)?.$field.get().into()),
            |call| {
                this(call)?.$field.set(call.get(0)?);
                Ok(Value::Void)
            },
        ))*
    };
}

fn macro_top(parser: &Parser) -> Value {
    parser
        .state
        .borrow()
        .macro_arguments
        .last()
        .map(|arguments| arguments.dictionary().clone())
        .into()
}

pub fn register(global: &Object) {
    let builder = ClassBuilder::new("KAGParser", |object| object.attach(Parser::new()))
        .constructor(|call| {
            this(call)?.owner.replace(Some(call.this()?.downgrade()));
            Ok(Value::Void)
        })
        .method("getNextTag", |call| this(call)?.next_tag())
        .method("hasLabel", |call| {
            let label = call.arg(0).string()?;
            let scenario = this(call)?.state.borrow().scenario.clone();
            Ok(scenario
                .is_some_and(|scenario| scenario.find(&label).is_some())
                .into())
        })
        .method("store", |call| Ok(this(call)?.store().into()))
        .property(
            "curStorage",
            |call| Ok(this(call)?.state.borrow().storage.as_str().into()),
            |call| this(call)?.load(&call.get::<String>(0)?).map(|()| Value::Void),
        );
    let builder = commands!(builder, {
        "loadScenario" => |parser, call| parser.load(&call.get::<String>(0)?);
        "goToLabel" => |parser, call| parser.go_to_label(&call.arg(0).string()?);
        "callLabel" => |parser, call| {
            parser.push_call();
            parser.go_to_label(&call.arg(0).string()?)
        };
        "assign" => |parser, call| {
            let source = call.arg(0).as_object().and_then(Object::native::<Parser>).ok_or(Error::InvalidObject)?;
            ok_after!(parser.assign(&source))
        };
        "clear" => |parser, _| ok_after!(parser.clear());
        "restore" => |parser, call| parser.restore(call.arg(0).object()?);
        "clearCallStack" => |parser, _| ok_after!(parser.clear_calls());
        "popMacroArgs" => |parser, _| parser.state.borrow_mut().macro_arguments.pop().map(drop).ok_or_else(syntax_error);
        "interrupt" => |parser, _| ok_after!(parser.interrupted.set(true));
        "resetInterrupt" => |parser, _| ok_after!(parser.interrupted.set(false));
    });
    let builder = getters!(builder, {
        "curLine" => |parser| (parser.state.borrow().line_number as i64).into();
        "curPos" => |parser| (parser.state.borrow().position as i64).into();
        "curLineStr" => |parser| parser.state.borrow().line.clone().into();
        "curLabel" => |parser| parser.state.borrow().label.clone().into();
        "macros" => |parser| parser.macros.clone().into();
        "paramMacros" => |parser| parser.parameter_macros.clone().into();
        "macroParams" => macro_top;
        "mp" => macro_top;
        "callStackDepth" => |parser| (parser.state.borrow().calls.len() as i64).into();
    });
    flags!(builder, {
        "processSpecialTags" => processes_special_tags,
        "ignoreCR" => ignores_cr,
        "debugLevel" => debug_level,
        "multiLineTagEnabled" => multi_line_tags,
    })
    .register(global);
}
