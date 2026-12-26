//! プラグインが加える、ストレージの種類。

use std::{
    cell::{Cell, OnceCell, Ref, RefCell, RefMut},
    io,
    sync::Arc,
};

use super::{Folder, LocalFolder, Storage};

/// `種類://場所/パス` の形の名前で使う、ファイルの集まり。どの名前も `場所/パス` の部分だけを渡す。
pub trait Media {
    fn exists(&self, name: &str) -> bool;
    fn read(&self, name: &str) -> io::Result<Vec<u8>>;
    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()>;
    /// フォルダーの直下にあるファイルの名前。
    fn list(&self, folder: &str) -> Vec<String>;
}

/// エンジン全体で使うストレージ。
///
/// `Media` は、ストレージから呼ばれている間に、ほかのファイルを読むことがある。
/// その間は中身を次の段に移し、そこから使えるようにする。
pub struct SharedStorage {
    first: Level,
    depth: Cell<usize>,
}

struct Level {
    storage: RefCell<Storage>,
    next: OnceCell<Box<Level>>,
}

impl Level {
    fn new(storage: Storage) -> Self {
        Self {
            storage: RefCell::new(storage),
            next: OnceCell::new(),
        }
    }

    fn next(&self) -> &Self {
        self.next.get_or_init(|| {
            let folder: Arc<dyn Folder> = Arc::new(LocalFolder::new(""));
            Box::new(Self::new(Storage::new(folder, "", None)))
        })
    }
}

impl SharedStorage {
    pub fn new(storage: Storage) -> Self {
        Self {
            first: Level::new(storage),
            depth: Cell::new(0),
        }
    }

    fn level(&self) -> &Level {
        (0..self.depth.get()).fold(&self.first, |level, _| level.next())
    }

    pub fn borrow(&self) -> Ref<'_, Storage> {
        self.level().storage.borrow()
    }

    pub fn borrow_mut(&self) -> RefMut<'_, Storage> {
        self.level().storage.borrow_mut()
    }

    /// `storage` は、`borrow_mut` で得たもの。
    pub(super) fn lend<T>(&self, storage: &mut Storage, run: impl FnOnce() -> T) -> T {
        let next = self.level().next();
        std::mem::swap(&mut *next.storage.borrow_mut(), storage);
        self.depth.set(self.depth.get() + 1);
        let result = run();
        self.depth.set(self.depth.get() - 1);
        std::mem::swap(&mut *next.storage.borrow_mut(), storage);
        result
    }
}
