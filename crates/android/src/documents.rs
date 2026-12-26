//! 利用者が選んだフォルダー。OS は、パスの代わりにアドレスでファイルを 1 つずつ渡す。

use std::{
    collections::HashMap,
    fs::File,
    io,
    os::fd::{FromRawFd, OwnedFd},
    sync::{Mutex, PoisonError},
    time::{Duration, SystemTime},
};

use krkrz_core::storage::{Folder, Item};

use crate::java::Java;

#[derive(Clone)]
struct Document {
    address: String,
    name: String,
    is_folder: bool,
    modified: SystemTime,
}

pub struct Documents {
    java: Java,
    address: String,
    /// 一覧を求めるのは遅いので、小文字のフォルダー名ごとに覚えておく。
    known: Mutex<HashMap<String, Vec<Document>>>,
}

/// `listFolder` の 1 行を読む。
fn document(line: &str) -> Option<Document> {
    let mut parts = line.splitn(4, '\t');
    let (address, kind, modified, name) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let modified = SystemTime::UNIX_EPOCH + Duration::from_millis(modified.parse().ok()?);
    Some(Document {
        address: address.into(),
        name: name.into(),
        is_folder: kind == "folder",
        modified,
    })
}

fn not_found(name: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("{name} が見つかりません"))
}

impl Documents {
    pub fn new(java: Java, address: &str) -> Self {
        Self {
            java,
            address: address.into(),
            known: Mutex::default(),
        }
    }

    fn content(&self, folder: &str) -> io::Result<Vec<Document>> {
        let folder = folder.trim_matches('/').to_lowercase();
        if let Some(known) = self
            .known
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&folder)
        {
            return Ok(known.clone());
        }
        let address = if folder.is_empty() {
            self.address.clone()
        } else {
            let found = self.find(&folder)?;
            if !found.is_folder {
                return Err(not_found(&folder));
            }
            found.address
        };
        let list = self.java.call("listFolder", &address, "")?;
        let content: Vec<Document> = list.lines().filter_map(document).collect();
        self.known
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(folder, content.clone());
        Ok(content)
    }

    fn find(&self, name: &str) -> io::Result<Document> {
        let name = name.trim_matches('/').to_lowercase();
        let (folder, own) = name.rsplit_once('/').unwrap_or(("", &name));
        self.content(folder)?
            .into_iter()
            .find(|document| document.name.to_lowercase() == own)
            .ok_or_else(|| not_found(&name))
    }

    /// 直下のフォルダーの名前とアドレス。
    pub fn folders(&self) -> Vec<(String, String)> {
        let folders = self
            .content("")
            .unwrap_or_default()
            .into_iter()
            .filter(|document| document.is_folder);
        folders
            .map(|document| (document.name, document.address))
            .collect()
    }
}

impl Folder for Documents {
    fn title(&self) -> String {
        self.java
            .call("nameOf", &self.address, "")
            .unwrap_or_else(|_| "選んだフォルダー".into())
    }

    fn items(&self, name: &str) -> Vec<Item> {
        let content = self.content(name).unwrap_or_default().into_iter();
        content
            .map(|document| Item {
                name: document.name,
                is_folder: document.is_folder,
            })
            .collect()
    }

    fn open(&self, name: &str) -> io::Result<File> {
        let number = self.java.call("openFile", &self.find(name)?.address, "")?;
        let number = number.parse().map_err(io::Error::other)?;
        // SAFETY: Java 側が手放したファイルなので、持ち主はここだけ。
        Ok(unsafe { OwnedFd::from_raw_fd(number) }.into())
    }

    fn modified(&self, name: &str) -> io::Result<SystemTime> {
        Ok(self.find(name)?.modified)
    }
}
