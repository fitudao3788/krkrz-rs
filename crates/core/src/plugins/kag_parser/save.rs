//! 読んでいる場所の保存と復元。

use krkrz_tjs2::{Error, Object, Result, Value};

use super::{CallSite, Conditions, Parser, arguments::Arguments, copy_members};

const NOT_EXCLUDED: i64 = -1;

impl Conditions {
    fn store(&self, target: &Object) {
        let excluded = |level: &Option<i64>| level.unwrap_or(NOT_EXCLUDED);
        let excluded_stack: String = self
            .excluded_stack
            .iter()
            .map(|level| format!("{:08x}", excluded(level) as i32))
            .collect();
        let executed_stack: String = self
            .executed_stack
            .iter()
            .map(|executed| if *executed { '1' } else { '0' })
            .collect();
        target.define("ExcludeLevel", excluded(&self.excluded).into());
        target.define("IfLevel", self.level.into());
        target.define("ExcludeLevelStack", excluded_stack.into());
        target.define("IfLevelExecutedStack", executed_stack.into());
    }

    fn restore(source: &Object) -> Result<Self> {
        let excluded = |level: i64| (level != NOT_EXCLUDED).then_some(level);
        let read = |name: &str| source.slot(&name.into()).unwrap_or_default();
        let stack = read("ExcludeLevelStack").string()?.to_string();
        let levels = stack.as_bytes().chunks(8).map(|digits| {
            let level = std::str::from_utf8(digits)
                .ok()
                .and_then(|digits| u32::from_str_radix(digits, 16).ok());
            excluded(i64::from(level.unwrap_or(u32::MAX) as i32))
        });
        let level = read("ExcludeLevel");
        Ok(Self {
            level: read("IfLevel").int()?,
            excluded: if level.is_void() {
                None
            } else {
                excluded(level.int()?)
            },
            excluded_stack: levels.collect(),
            executed_stack: read("IfLevelExecutedStack")
                .string()?
                .to_string()
                .bytes()
                .map(|digit| digit == b'1')
                .collect(),
        })
    }
}

impl CallSite {
    fn store(&self) -> Object {
        let target = Object::dictionary();
        target.define("storage", self.storage.as_str().into());
        target.define("label", self.label.clone().into());
        target.define("offset", (self.offset as i64).into());
        target.define("orgLineStr", self.original_line.clone().into());
        target.define("lineBuffer", self.line.clone().into());
        target.define("pos", (self.position as i64).into());
        target.define("lineBufferUsing", self.uses_buffer.into());
        target.define("macroArgStackBase", (self.macro_base as i64).into());
        target.define("macroArgStackDepth", (self.macro_depth as i64).into());
        self.conditions.store(&target);
        target
    }

    fn restore(source: &Object) -> Result<Self> {
        let read = |name: &str| source.slot(&name.into()).unwrap_or_default();
        let number = |name: &str| -> Result<usize> { Ok(read(name).int()?.max(0) as usize) };
        Ok(Self {
            storage: read("storage").string()?.to_string(),
            label: read("label").string()?,
            offset: number("offset")?,
            original_line: read("orgLineStr").string()?,
            line: read("lineBuffer").string()?,
            position: number("pos")?,
            uses_buffer: read("lineBufferUsing").truthy(),
            macro_base: number("macroArgStackBase")?,
            macro_depth: number("macroArgStackDepth")?,
            conditions: Conditions::restore(source)?,
        })
    }
}

impl Parser {
    pub fn store(&self) -> Object {
        let copy = |source: &Object| {
            let target = Object::dictionary();
            copy_members(source, &target);
            Value::from(target)
        };
        let state = self.state.borrow();
        let target = Object::dictionary();
        target.define("macros", copy(&self.macros));
        target.define("paramMacros", copy(&self.parameter_macros));
        let arguments = state
            .macro_arguments
            .iter()
            .map(|arguments| arguments.to_array().into());
        target.define("macroArgs", Object::array(arguments.collect()).into());
        target.define(
            "callStack",
            Object::array(state.calls.iter().map(|site| site.store().into()).collect()).into(),
        );
        target.define("storageName", state.storage.as_str().into());
        target.define(
            "storageShortName",
            crate::storage::file_name(&state.storage).into(),
        );
        target.define("curLine", (state.line_number as i64).into());
        target.define("curPos", (state.position as i64).into());
        target.define("lineBuffer", state.line.clone().into());
        target.define("lineBufferUsing", state.uses_buffer.into());
        target.define("curLabel", state.label.clone().into());
        state.conditions.store(&target);
        target.define("macroArgStackBase", (state.macro_base as i64).into());
        target.define("macroArgStackDepth", (state.macro_arguments.len() as i64).into());
        target
    }

    /// 保存したときの最後のラベルに戻る。
    pub fn restore(&self, source: &Object) -> Result<()> {
        let read = |name: &str| source.slot(&name.into()).unwrap_or_default();
        for (name, target) in [("macros", &self.macros), ("paramMacros", &self.parameter_macros)] {
            if let Some(macros) = read(name).as_object() {
                copy_members(macros, target);
            }
        }
        let items = |name: &str| {
            let items = read(name)
                .as_object()
                .and_then(|array| array.items().map(|items| items.borrow().clone()));
            items.unwrap_or_default()
        };
        let macro_arguments = items("macroArgs")
            .iter()
            .map(Arguments::from_array)
            .collect::<Result<Vec<_>>>()?;
        if read("macroArgStackDepth").int()? != macro_arguments.len() as i64 {
            return Err(Error::message("セーブデータのシナリオの情報が壊れています"));
        }
        let calls = items("callStack")
            .iter()
            .map(|site| CallSite::restore(site.object()?))
            .collect::<Result<Vec<_>>>()?;
        {
            let mut state = self.state.borrow_mut();
            state.scenario = None;
            state.macro_base = macro_arguments.len();
            state.macro_arguments = macro_arguments;
            state.calls = calls;
        }
        self.load(&read("storageName").string()?.to_string())?;
        self.go_to_label(&read("curLabel").string()?)?;
        let mut state = self.state.borrow_mut();
        state.conditions = Conditions::restore(source)?;
        state.macro_base = read("macroArgStackBase").int()?.max(0) as usize;
        Ok(())
    }
}
