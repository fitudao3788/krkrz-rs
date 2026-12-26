//! タグに渡す引数の一覧。

use krkrz_tjs2::{Object, Result, Str, Value};

pub const TAG_NAME: &str = "tagname";

/// タグ 1 つ分の属性。書かれた順番も覚えている。
#[derive(Clone)]
pub struct Arguments {
    values: Object,
    names: Vec<Str>,
}

impl Default for Arguments {
    fn default() -> Self {
        Self {
            values: Object::dictionary(),
            names: Vec::new(),
        }
    }
}

impl Arguments {
    pub fn tag(name: &str) -> Self {
        let mut arguments = Self::default();
        arguments.add(TAG_NAME.into(), name.into());
        arguments
    }

    pub fn add(&mut self, name: Str, value: Value) {
        self.values.put(name.clone(), value, 0);
        self.names.push(name);
    }

    pub fn get(&self, name: &str) -> Value {
        self.values.slot(&name.into()).unwrap_or_default()
    }

    pub fn text(&self, name: &str) -> Result<Str> {
        self.get(name).string()
    }

    pub fn pairs(&self) -> Vec<(Str, Value)> {
        self.names
            .iter()
            .map(|name| (name.clone(), self.values.slot(name).unwrap_or_default()))
            .collect()
    }

    pub fn dictionary(&self) -> &Object {
        &self.values
    }

    /// スクリプトに返す形。属性の名前の一覧が `taglist` に入る。
    pub fn to_tag(&self) -> Value {
        let names = self.names.iter().map(|name| name.clone().into()).collect();
        self.values.define("taglist", Object::array(names).into());
        self.values.clone().into()
    }

    /// 名前と値を交互に並べた配列。
    pub fn to_array(&self) -> Object {
        Object::array(
            self.pairs()
                .into_iter()
                .flat_map(|(name, value)| [name.into(), value])
                .collect(),
        )
    }

    pub fn from_array(array: &Value) -> Result<Self> {
        let mut arguments = Self::default();
        for (name, value) in pairs(array)? {
            arguments.add(name, value);
        }
        Ok(arguments)
    }
}

/// 名前と値が交互に並んだ配列を読む。
pub fn pairs(array: &Value) -> Result<Vec<(Str, Value)>> {
    let items = array
        .object()?
        .items()
        .map(|items| items.borrow().clone())
        .unwrap_or_default();
    items
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Ok((pair[0].string()?, pair[1].clone())))
        .collect()
}
