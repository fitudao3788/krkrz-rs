//! 遊ぶゲームの一覧。

use std::{
    fs,
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use krkrz_launcher::{Game, is_game, open_folder};

use crate::{documents::Documents, java::Java};

struct Entry {
    title: String,
    address: String,
    /// 最後に遊んだ時刻 (1970 年からの秒)。まだなら 0。
    played: u64,
}

pub struct Library {
    java: Java,
    /// 一覧とセーブデータを置くフォルダー。
    folder: PathBuf,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// フォルダーの名前に使えない文字を置き換える。
fn safe_name(title: &str) -> String {
    title
        .chars()
        .map(|letter| {
            if letter.is_control() || "/\\:*?\"<>|.".contains(letter) {
                '_'
            } else {
                letter
            }
        })
        .collect()
}

impl Library {
    pub fn new(java: Java, folder: PathBuf) -> Self {
        Self { java, folder }
    }

    fn list_path(&self) -> PathBuf {
        self.folder.join("games.txt")
    }

    /// 1 行に 1 つ、アドレス、名前、最後に遊んだ時刻が並ぶ。最後に遊んだものが先頭。
    fn entries(&self) -> Vec<Entry> {
        let list = fs::read_to_string(self.list_path()).unwrap_or_default();
        let entry = |line: &str| {
            let mut fields = line.split('\t');
            Some(Entry {
                address: fields.next()?.into(),
                title: fields.next()?.into(),
                played: fields.next().and_then(|time| time.parse().ok()).unwrap_or(0),
            })
        };
        list.lines().filter_map(entry).collect()
    }

    fn save(&self, entries: &[Entry]) {
        let list: String = entries
            .iter()
            .map(|entry| format!("{}\t{}\t{}\n", entry.address, entry.title, entry.played))
            .collect();
        if let Err(error) = fs::create_dir_all(&self.folder).and_then(|()| fs::write(self.list_path(), list))
        {
            eprintln!("ゲームの一覧を保存できません: {error}");
        }
    }

    /// 選んだフォルダーか、その直下にあるゲームを一覧に加える。
    fn add(&self, entries: &mut Vec<Entry>) {
        let Ok(address) = self.java.call("chooseFolder", "", "") else {
            return;
        };
        let chosen = Documents::new(self.java.clone(), &address);
        let found = if is_game(&chosen) {
            vec![(krkrz_core::storage::Folder::title(&chosen), address)]
        } else {
            let is_game =
                |(_, address): &(String, String)| is_game(&Documents::new(self.java.clone(), address));
            chosen.folders().into_iter().filter(is_game).collect()
        };
        if found.is_empty() {
            self.java.inform("選んだフォルダーに、吉里吉里のゲームが見つかりません。\ndata.xp3 などのあるフォルダーを選んでください。");
        }
        for (title, address) in found {
            entries.retain(|entry| entry.address != address);
            entries.push(Entry {
                title: title.replace(['\n', '\t'], " "),
                address,
                played: 0,
            });
        }
        self.save(entries);
    }

    /// 一覧の画面を見せる。戻るで閉じたときは `None`。
    fn show(&self, entries: &[Entry]) -> Option<String> {
        let rows: String = entries
            .iter()
            .map(|entry| {
                let is_present = is_game(&Documents::new(self.java.clone(), &entry.address));
                format!("{}\t{}\t{}\n", entry.played, u8::from(is_present), entry.title)
            })
            .collect();
        self.java.call("chooseGame", &rows, "").ok()
    }

    /// 遊ぶゲームが決まるまで、一覧を見せる。
    pub fn choose_game(&self) -> Option<Game> {
        loop {
            let mut entries = self.entries();
            let answer = self.show(&entries)?;
            let mut words = answer.split(' ');
            let action = words.next()?;
            let index = words
                .next()
                .and_then(|index| index.parse().ok())
                .filter(|index| *index < entries.len());
            match (action, index) {
                ("add", _) => self.add(&mut entries),
                ("forget", Some(index)) => {
                    entries.remove(index);
                    self.save(&entries);
                }
                ("play", Some(index)) => {
                    if let Some(game) = self.open(&mut entries, index) {
                        return Some(game);
                    }
                }
                _ => {}
            }
        }
    }

    /// ゲームを開き、開けたら一覧の先頭に移す。
    fn open(&self, entries: &mut [Entry], index: usize) -> Option<Game> {
        let entry = &entries[index];
        let folder = Arc::new(Documents::new(self.java.clone(), &entry.address));
        let save = self.folder.join("save").join(safe_name(&entry.title));
        match open_folder(folder, None, &save) {
            Ok(game) => {
                entries[..=index].rotate_right(1);
                entries[0].played = now();
                self.save(entries);
                Some(game)
            }
            Err(error) => {
                self.java
                    .inform(&format!("{} を始められません。\n{error}", entry.title));
                None
            }
        }
    }
}
