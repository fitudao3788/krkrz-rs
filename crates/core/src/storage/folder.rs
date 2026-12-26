//! ゲームのファイルがある場所。

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub is_folder: bool,
}

/// 読むだけのフォルダー。名前は `/` で区切り、大文字と小文字を区別しない。
pub trait Folder: Send + Sync {
    /// 利用者に見せる名前。
    fn title(&self) -> String;
    /// `name` のフォルダーの直下にあるもの。`name` が空なら、このフォルダーの直下。
    fn items(&self, name: &str) -> Vec<Item>;
    fn open(&self, name: &str) -> io::Result<File>;
    fn modified(&self, name: &str) -> io::Result<SystemTime>;

    /// パスでも開けるなら、そのパス。
    fn path(&self, _name: &str) -> Option<PathBuf> {
        None
    }

    /// `name` にあるもの。
    fn item(&self, name: &str) -> Option<Item> {
        let name = name.trim_matches('/');
        let (parent, own) = name.rsplit_once('/').unwrap_or(("", name));
        self.items(parent)
            .into_iter()
            .find(|item| item.name.to_lowercase() == own.to_lowercase())
    }

    fn is_file(&self, name: &str) -> bool {
        self.item(name).is_some_and(|item| !item.is_folder)
    }

    fn is_folder(&self, name: &str) -> bool {
        name.trim_matches('/').is_empty() || self.item(name).is_some_and(|item| item.is_folder)
    }
}

/// `path` の直下にあるもの。
pub fn list(path: &Path) -> Vec<Item> {
    let items = fs::read_dir(path).into_iter().flatten().flatten();
    items
        .map(|item| Item {
            name: item.file_name().to_string_lossy().into_owned(),
            is_folder: item.path().is_dir(),
        })
        .collect()
}

/// パスで開けるフォルダー。
pub struct LocalFolder(PathBuf);

impl LocalFolder {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    /// 大文字と小文字を区別するファイルシステムでも、名前の違いを吸収する。
    fn find(&self, name: &str) -> PathBuf {
        let direct = self.0.join(name);
        if cfg!(windows) || direct.exists() {
            return direct;
        }
        let mut path = self.0.clone();
        for part in name.split('/').filter(|part| !part.is_empty()) {
            let found = list(&path)
                .into_iter()
                .find(|item| item.name.to_lowercase() == part.to_lowercase());
            path.push(found.map_or_else(|| part.into(), |item| item.name));
        }
        path
    }
}

impl Folder for LocalFolder {
    fn title(&self) -> String {
        self.0
            .file_name()
            .unwrap_or(self.0.as_os_str())
            .to_string_lossy()
            .into_owned()
    }

    fn items(&self, name: &str) -> Vec<Item> {
        list(&self.find(name))
    }

    fn open(&self, name: &str) -> io::Result<File> {
        File::open(self.find(name))
    }

    fn modified(&self, name: &str) -> io::Result<SystemTime> {
        fs::metadata(self.find(name))?.modified()
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        Some(self.find(name))
    }

    fn is_file(&self, name: &str) -> bool {
        self.find(name).is_file()
    }

    fn is_folder(&self, name: &str) -> bool {
        self.find(name).is_dir()
    }
}
