//! DLL プラグインが加える画像の形式。

use std::{cell::RefCell, io, rc::Rc};

use krkrz_graphics::{Bitmap, Picture};
use krkrz_tjs2::{Result, Value};

pub trait ImagePlugin {
    fn load(&self, bytes: Vec<u8>) -> io::Result<Picture>;

    /// 画像の情報の辞書。扱わなければ `None`。
    fn header(&self, bytes: Vec<u8>) -> Option<Result<Value>>;

    /// 保存するファイルの内容。扱わなければ `None`。
    fn save(&self, image: &Bitmap, kind: &str) -> Option<Result<Vec<u8>>>;

    /// 保存できる形式なら、指定できる情報の説明。
    fn save_options(&self, kind: &str) -> Option<Result<Value>>;
}

/// 拡張子 (`.` を含む小文字) ごとの形式。後から加えたものを優先する。
#[derive(Default)]
pub struct ImagePlugins(RefCell<Vec<(String, Rc<dyn ImagePlugin>)>>);

impl ImagePlugins {
    pub fn register(&self, extension: &str, plugin: Rc<dyn ImagePlugin>) {
        self.0.borrow_mut().push((extension.to_lowercase(), plugin));
    }

    pub fn unregister(&self, extension: &str) {
        let extension = extension.to_lowercase();
        let mut plugins = self.0.borrow_mut();
        if let Some(at) = plugins.iter().rposition(|(known, _)| *known == extension) {
            plugins.remove(at);
        }
    }

    /// 加えた拡張子 (`.` を含まない)。
    pub fn extensions(&self) -> Vec<String> {
        let plugins = self.0.borrow();
        let names = plugins
            .iter()
            .map(|(extension, _)| extension.trim_start_matches('.').to_owned());
        names.collect()
    }

    /// `name` の拡張子の形式。
    pub fn of_file(&self, name: &str) -> Option<Rc<dyn ImagePlugin>> {
        let name = name.to_lowercase();
        let plugins = self.0.borrow();
        let found = plugins
            .iter()
            .rev()
            .find(|(extension, _)| name.ends_with(extension.as_str()));
        found.map(|(_, plugin)| plugin.clone())
    }

    /// 新しいものから順の、すべての形式。
    pub fn all(&self) -> Vec<Rc<dyn ImagePlugin>> {
        self.0
            .borrow()
            .iter()
            .rev()
            .map(|(_, plugin)| plugin.clone())
            .collect()
    }
}
