//! ファイルを選ぶ画面。

use std::{
    cell::RefCell,
    fs, io,
    path::{Path, PathBuf},
};

use krkrz_graphics::Rect;

use super::{ACCEPTED, Align, CANCELLED, Control, Dialog, Event, Kind, finish, message, notice, wait};
use crate::{
    engine::engine,
    platform::{FileRequest, Question},
};

const PLACES: i64 = 100;
const PARENT: i64 = 101;
const LIST: i64 = 102;
const NAME: i64 = 103;
const FILTERS: i64 = 104;

/// 利用者のフォルダーの中で、よく使う場所。
const COMMON_FOLDERS: [&str; 4] = ["Desktop", "Documents", "Downloads", "Pictures"];

struct Entry {
    name: String,
    is_folder: bool,
}

#[cfg(windows)]
fn is_hidden(entry: &fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 2;
    entry
        .metadata()
        .is_ok_and(|metadata| metadata.file_attributes() & HIDDEN != 0)
}

#[cfg(not(windows))]
fn is_hidden(entry: &fs::DirEntry) -> bool {
    entry.file_name().as_encoded_bytes().starts_with(b".")
}

/// フォルダーの中のもの。フォルダーを先に、名前の順に並べる。
fn list(folder: &Path, extensions: &[String]) -> io::Result<Vec<Entry>> {
    let has_extension = |path: &Path| {
        let extension = path.extension().unwrap_or_default();
        extensions.is_empty()
            || extensions
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
    };
    let mut entries: Vec<_> = fs::read_dir(folder)?
        .flatten()
        .filter(|entry| !is_hidden(entry))
        .map(|entry| (entry.path().is_dir(), entry))
        .filter(|(is_folder, entry)| *is_folder || has_extension(&entry.path()))
        .map(|(is_folder, entry)| Entry {
            name: entry.file_name().to_string_lossy().into_owned(),
            is_folder,
        })
        .collect();
    entries.sort_by_cached_key(|entry| (!entry.is_folder, entry.name.to_lowercase()));
    Ok(entries)
}

/// 移れる場所。今のフォルダーと、それを含むフォルダー、よく使う場所、ドライブの順。
fn places(folder: &Path, roots: &[PathBuf]) -> Vec<PathBuf> {
    let home = std::env::home_dir();
    let common = home
        .iter()
        .flat_map(|home| {
            COMMON_FOLDERS
                .map(|name| home.join(name))
                .into_iter()
                .chain([home.clone()])
        })
        .filter(|path| path.is_dir());
    let mut places: Vec<PathBuf> = Vec::new();
    let candidates = folder.ancestors().map(PathBuf::from);
    for place in candidates.chain(common).chain(roots.iter().cloned()) {
        if !places.contains(&place) {
            places.push(place);
        }
    }
    places
}

enum Choice {
    Folder(PathBuf),
    File(PathBuf),
}

struct Chooser<'a> {
    request: &'a FileRequest,
    roots: Vec<PathBuf>,
    folder: PathBuf,
    places: Vec<PathBuf>,
    entries: Vec<Entry>,
    dialog: RefCell<Dialog>,
}

impl<'a> Chooser<'a> {
    fn new(request: &'a FileRequest, roots: Vec<PathBuf>) -> Self {
        let label = |left, top, text| {
            let kind = Kind::Label {
                align: Align::Left,
                is_centered: true,
                is_sunken: false,
            };
            Control::new(-1, kind, Rect::new(left, top, 46, 13), text)
        };
        let button = |id, left, top, is_default, text| {
            Control::new(
                id,
                Kind::Button { is_default },
                Rect::new(left, top, 54, 15),
                text,
            )
        };
        let field = Kind::Field {
            is_multiline: false,
            is_read_only: false,
        };
        let mut filters = Control::new(FILTERS, Kind::Choice, Rect::new(56, 208, 194, 13), "");
        filters.items = request.filters.iter().map(|(label, _)| label.clone()).collect();
        filters.current = (!filters.items.is_empty()).then_some(0);
        let (accepting, title) = if request.is_save {
            ("保存", "名前を付けて保存")
        } else {
            ("開く", "ファイルを開く")
        };
        let title = if request.title.is_empty() {
            title
        } else {
            &request.title
        };
        let controls = vec![
            label(8, 8, "場所"),
            Control::new(PLACES, Kind::Choice, Rect::new(56, 8, 194, 13), ""),
            button(PARENT, 258, 7, false, "上へ"),
            Control::new(
                LIST,
                Kind::List { is_multiple: false },
                Rect::new(8, 28, 304, 152),
                "",
            ),
            label(8, 188, "ファイル名"),
            Control::new(NAME, field, Rect::new(56, 188, 194, 13), &request.name),
            label(8, 208, "種類"),
            filters,
            button(ACCEPTED, 258, 187, true, accepting),
            button(CANCELLED, 258, 207, false, "キャンセル"),
        ];
        let mut dialog = Dialog::new(title, (320, 230), 9, controls);
        dialog.focus(LIST);
        Self {
            request,
            roots,
            folder: PathBuf::new(),
            places: Vec::new(),
            entries: Vec::new(),
            dialog: RefCell::new(dialog),
        }
    }

    /// 種類のうち、選ばれているものの拡張子。
    fn extensions(&self) -> &[String] {
        let index = self.current(FILTERS).unwrap_or(0);
        self.request
            .filters
            .get(index)
            .map_or(&[], |(_, extensions)| extensions)
    }

    fn current(&self, id: i64) -> Option<usize> {
        self.dialog.borrow_mut().find(id)?.current
    }

    fn name(&self) -> String {
        let mut dialog = self.dialog.borrow_mut();
        dialog
            .find(NAME)
            .map_or(String::new(), |field| field.text.trim().into())
    }

    fn set_name(&self, name: &str) {
        if let Some(field) = self.dialog.borrow_mut().find(NAME) {
            field.text = name.into();
        }
    }

    /// 開けなければ、今の場所にとどまる。
    fn enter(&mut self, folder: PathBuf) -> io::Result<()> {
        self.entries = list(&folder, self.extensions())?;
        self.places = places(&folder, &self.roots);
        self.folder = folder;
        let mut dialog = self.dialog.borrow_mut();
        let fill = |control: Option<&mut Control>, items: Vec<String>, current| {
            if let Some(control) = control {
                control.marks = vec![false; items.len()];
                (control.items, control.current, control.top) = (items, current, 0);
            }
        };
        let names = self.entries.iter().map(|entry| match entry.is_folder {
            true => format!("[{}]", entry.name),
            false => entry.name.clone(),
        });
        fill(dialog.find(LIST), names.collect(), None);
        let paths = self.places.iter().map(|place| place.display().to_string());
        fill(dialog.find(PLACES), paths.collect(), Some(0));
        Ok(())
    }

    fn enter_or_tell(&mut self, folder: PathBuf) {
        let shown = folder.display().to_string();
        if let Err(error) = self.enter(folder) {
            self.tell(&format!("{shown}\nを開けません。{error}"));
        }
    }

    fn tell(&self, text: &str) {
        let title = self.dialog.borrow().title.clone();
        message::ask(Question::Inform, text, &title);
    }

    /// 名前の欄の表すもの。拡張子を省いていれば補う。
    fn choice(&self) -> Option<Choice> {
        let name = self.name();
        if name.is_empty() {
            return None;
        }
        let mut path = self.folder.join(&name);
        if path.is_dir() {
            return Some(Choice::Folder(path));
        }
        let needs_extension = path.extension().is_none() && !path.is_file();
        if needs_extension && !self.request.extension.is_empty() {
            path.set_extension(&self.request.extension);
        }
        Some(Choice::File(path))
    }

    fn is_acceptable(&self, path: &Path) -> bool {
        let shown = path.file_name().unwrap_or_default().to_string_lossy();
        if !self.request.is_save {
            if !path.is_file() {
                self.tell(&format!("{shown}\nが見つかりません。"));
            }
            return path.is_file();
        }
        if !path.parent().is_some_and(Path::is_dir) {
            self.tell("フォルダーが見つかりません。");
            return false;
        }
        let title = self.dialog.borrow().title.clone();
        !path.exists()
            || message::ask(
                Question::YesNo,
                &format!("{shown}\nは既にあります。上書きしますか？"),
                &title,
            )
    }

    fn accept(&mut self) -> Option<PathBuf> {
        match self.choice()? {
            Choice::Folder(folder) => {
                self.enter_or_tell(folder);
                self.set_name("");
                None
            }
            Choice::File(path) => self.is_acceptable(&path).then_some(path),
        }
    }

    fn choose(&mut self) -> Option<PathBuf> {
        loop {
            let Event::Command { id, notice } = wait(&self.dialog)? else {
                continue;
            };
            match id {
                CANCELLED => return None,
                ACCEPTED => {
                    let chosen = self.accept();
                    if chosen.is_some() {
                        return chosen;
                    }
                }
                PARENT => {
                    if let Some(parent) = self.folder.parent() {
                        self.enter_or_tell(parent.into());
                    }
                }
                PLACES => {
                    if let Some(index) = self.current(PLACES) {
                        self.enter_or_tell(self.places[index].clone());
                    }
                }
                FILTERS => self.enter_or_tell(self.folder.clone()),
                LIST => {
                    let Some(entry) = self.current(LIST).and_then(|index| self.entries.get(index)) else {
                        continue;
                    };
                    let is_double = notice == notice::DOUBLE_CLICKED;
                    if entry.is_folder {
                        if is_double {
                            self.enter_or_tell(self.folder.join(&entry.name));
                        }
                        continue;
                    }
                    self.set_name(&entry.name);
                    if is_double && let Some(path) = self.accept() {
                        return Some(path);
                    }
                }
                _ => {}
            }
        }
    }
}

/// ゲームを進めながら、ファイルを選んでもらう。フォルダーの中を見られない機種では、OS に任せる。
pub fn choose_file(request: &FileRequest) -> Option<PathBuf> {
    let engine = engine();
    let roots = engine.platform.file_roots();
    if roots.is_empty() || engine.windows.bounds().is_none() {
        return engine.platform.select_file(request);
    }
    let starts = [
        request.folder.clone(),
        std::env::home_dir(),
        roots.first().cloned(),
    ];
    let mut chooser = Chooser::new(request, roots);
    let is_open = |folder: PathBuf| chooser.enter(folder).is_ok();
    if !starts.into_iter().flatten().any(is_open) {
        return engine.platform.select_file(request);
    }
    let chosen = chooser.choose();
    finish();
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_first() {
        let folder = std::env::temp_dir().join(format!("krkrz-rs-files-{}", std::process::id()));
        fs::create_dir_all(folder.join("z")).unwrap();
        for name in ["b.KS", "a.ks", "c.txt"] {
            fs::write(folder.join(name), "").unwrap();
        }
        let names = |extensions: &[String]| -> Vec<String> {
            let entries = list(&folder, extensions).unwrap();
            entries.into_iter().map(|entry| entry.name).collect()
        };
        let (scripts, all) = (names(&["ks".into()]), names(&[]));
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(scripts, ["z", "a.ks", "b.KS"]);
        assert_eq!(all, ["z", "a.ks", "b.KS", "c.txt"]);
    }

    #[test]
    fn completes_extensions() {
        let request = FileRequest {
            name: "krkrz-rs-none".into(),
            extension: "bmp".into(),
            is_save: true,
            ..Default::default()
        };
        let mut chooser = Chooser::new(&request, Vec::new());
        chooser.enter(std::env::temp_dir()).unwrap();
        let Some(Choice::File(path)) = chooser.choice() else {
            panic!("ファイルとして扱う")
        };
        assert_eq!(path.file_name().unwrap(), "krkrz-rs-none.bmp");
        assert_eq!(chooser.places[0], chooser.folder);
    }
}
