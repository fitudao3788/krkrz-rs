//! XP3 アーカイブを開き、名前でファイルを読む。

use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io,
    path::Path,
    sync::Arc,
};

use crate::{Cipher, Entry, EntryReader, index::read_index};

pub struct Archive {
    file: Arc<File>,
    entries: Vec<Entry>,
    by_name: HashMap<String, usize>,
    /// `/` で終わるフォルダーの名前と、その直下のファイル。
    folders: BTreeMap<String, Vec<String>>,
    cipher: Option<Arc<dyn Cipher>>,
}

impl Archive {
    pub fn open(path: impl AsRef<Path>, cipher: Option<Arc<dyn Cipher>>) -> io::Result<Self> {
        Self::from_file(File::open(path)?, cipher)
    }

    /// `cipher` は保護されたファイルだけに使う。
    pub fn from_file(file: File, cipher: Option<Arc<dyn Cipher>>) -> io::Result<Self> {
        let entries = read_index(&file)?;
        let mut by_name = HashMap::with_capacity(entries.len());
        let mut folders = BTreeMap::<String, Vec<String>>::new();
        for (position, entry) in entries.iter().enumerate() {
            let name = normalize(&entry.name);
            let (folder, file) = name.split_at(name.rfind('/').map_or(0, |at| at + 1));
            if !file.is_empty() {
                match folders.get_mut(folder) {
                    Some(files) => files.push(file.into()),
                    None => drop(folders.insert(folder.into(), vec![file.into()])),
                }
            }
            by_name.insert(name, position);
        }
        Ok(Self {
            file: Arc::new(file),
            entries,
            by_name,
            folders,
            cipher,
        })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// ファイルのあるすべてのフォルダー。小文字で `/` で終わる。
    pub fn folders(&self) -> impl Iterator<Item = &str> {
        self.folders.keys().map(String::as_str)
    }

    /// フォルダーの直下にあるファイルの、小文字にそろえた名前。
    pub fn files_in(&self, folder: &str) -> &[String] {
        self.folders.get(folder).map_or(&[], Vec::as_slice)
    }

    /// 大文字と小文字、`\` と `/` を区別せずに探す。
    pub fn find(&self, name: &str) -> Option<&Entry> {
        self.by_name
            .get(&normalize(name))
            .map(|&position| &self.entries[position])
    }

    pub fn reader(&self, entry: &Entry) -> io::Result<EntryReader> {
        // 保護の印は、復号の必要なしに付いていることもある。
        let cipher = self.cipher.as_ref();
        let decryptor = cipher
            .filter(|cipher| entry.protected || cipher.applies_to_all())
            .map(|cipher| cipher.decryptor(entry.hash));
        Ok(EntryReader::new(self.file.clone(), entry, decryptor))
    }
}

fn normalize(name: &str) -> String {
    name.replace('\\', "/").to_lowercase()
}
