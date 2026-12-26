//! スクリプトから見えるファイル。
//!
//! ゲームのフォルダーは読むだけにし、書き込みは別のフォルダーに分ける。

mod folder;
mod lz4;
mod media;
mod photoshop;

use std::{
    collections::HashMap,
    fs::{self, File},
    io,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Weak},
};

use krkrz_graphics::psd::Psd;
use krkrz_psb::{Chunk, Document};
use krkrz_xp3::{Archive, Cipher};

use crate::engine::engine;

/// ゲームのフォルダーを表す、スクリプト上の名前。
pub const GAME_ROOT: &str = "file://./c/game/";
/// 利用者のフォルダーを表す、スクリプト上の名前。
pub const USER_ROOT: &str = "file://./c/user/";

/// 利用者が選んだファイルを表す、スクリプト上の名前。番号とファイル名が続く。
const GRANTED_ROOT: &str = "file://./h/";

/// Direct3D で描くスクリプトが、モデルの名前に付ける前置き。スクリプトの経路によらず同じモデルを使えるようにする。
const DIRECT3D_MODEL_PREFIX: &str = "dx_";
/// 縮められたファイルを展開して読むための、名前の前置き。
const COMPRESSED_ROOT: &str = "lzfs://./";
/// `psb://ファイル名/項目名` で、PSB の中の画像などを読むための、名前の前置き。
const DOCUMENT_ROOT: &str = "psb://";
/// `psd://ファイル名/` に続けて、PSD の中のレイヤーを画像として読むための、名前の前置き。
const PHOTOSHOP_ROOT: &str = "psd://";
/// 続けて使われる分だけ、開いた PSB を残しておく数。
const KEPT_DOCUMENTS: usize = 4;

pub use folder::{Folder, Item, LocalFolder};
pub use krkrz_audio::ReadSeek;
pub use lz4::decompress;
pub use media::{Media, SharedStorage};
pub use photoshop::layer_name;

pub struct Storage {
    game: Arc<dyn Folder>,
    /// 書き込み先。同じ名前なら、ゲームのフォルダーより優先して読む。
    writable: PathBuf,
    cipher: Option<Arc<dyn Cipher>>,
    archives: HashMap<String, Option<Arc<Archive>>>,
    /// 後に加えたものを優先する。
    auto_paths: Vec<String>,
    /// 自動検索パスにあるファイル名と、その完全な名前。
    auto_files: Option<HashMap<String, String>>,
    current: String,
    /// 最近使った PSB と、その完全な名前。新しいものほど後ろにある。
    documents: Vec<(String, Document)>,
    /// スクリプトが開いている PSD と、その小文字のファイル名。
    shared_photoshops: HashMap<String, Weak<Psd>>,
    /// 最後に使った PSD と、その名前。
    last_photoshop: Option<(String, Arc<Psd>)>,
    /// 利用者が選んだ、ゲームの外のファイルやフォルダー。
    granted: Vec<PathBuf>,
    /// プラグインが加えたストレージと、その小文字の種類の名前。
    media: HashMap<String, Rc<dyn Media>>,
}

/// 実際のファイルやフォルダーの場所。
enum Place<'a> {
    Local(PathBuf),
    /// ゲームのフォルダーの中での名前。
    Game(&'a dyn Folder, String),
}

impl Place<'_> {
    fn is_file(&self) -> bool {
        match self {
            Self::Local(path) => path.is_file(),
            Self::Game(folder, name) => folder.is_file(name),
        }
    }

    fn is_folder(&self) -> bool {
        match self {
            Self::Local(path) => path.is_dir(),
            Self::Game(folder, name) => folder.is_folder(name),
        }
    }

    fn items(&self) -> Vec<Item> {
        match self {
            Self::Local(path) => folder::list(path),
            Self::Game(folder, name) => folder.items(name),
        }
    }

    fn open(&self) -> io::Result<File> {
        match self {
            Self::Local(path) => File::open(path),
            Self::Game(folder, name) => folder.open(name),
        }
    }

    fn modified(&self) -> io::Result<std::time::SystemTime> {
        match self {
            Self::Local(path) => fs::metadata(path)?.modified(),
            Self::Game(folder, name) => folder.modified(name),
        }
    }
}

fn not_found(name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("ストレージ {name} が見つかりません"),
    )
}

/// 最後の `/`、`\`、`>` より後ろの部分。
pub fn file_name(name: &str) -> &str {
    name.rsplit(['/', '\\', '>']).next().unwrap_or(name)
}

pub fn folder_name(name: &str) -> &str {
    &name[..name.len() - file_name(name).len()]
}

/// `.` を含む拡張子。
pub fn extension(name: &str) -> &str {
    let file = file_name(name);
    file.rfind('.').map_or("", |at| &file[at..])
}

pub fn without_extension(name: &str) -> &str {
    let file = file_name(name);
    file.rfind('.').map_or(file, |at| &file[..at])
}

impl Storage {
    pub fn new(game: Arc<dyn Folder>, writable: impl Into<PathBuf>, cipher: Option<Arc<dyn Cipher>>) -> Self {
        Self {
            game,
            writable: writable.into(),
            cipher,
            archives: HashMap::new(),
            auto_paths: Vec::new(),
            auto_files: None,
            current: GAME_ROOT.into(),
            documents: Vec::new(),
            shared_photoshops: HashMap::new(),
            last_photoshop: None,
            granted: Vec::new(),
            media: HashMap::new(),
        }
    }

    pub fn set_current(&mut self, folder: &str) {
        self.current = self.normalize(folder);
    }

    pub fn add_media(&mut self, kind: &str, media: Rc<dyn Media>) {
        self.media.insert(kind.to_lowercase(), media);
        self.auto_files = None;
    }

    pub fn remove_media(&mut self, kind: &str) {
        self.media.remove(&kind.to_lowercase());
        self.auto_files = None;
    }

    /// プラグインの加えたストレージでの名前なら、その種類と残りの部分に分ける。
    fn split_media<'a>(&self, name: &'a str) -> Option<(Rc<dyn Media>, &'a str)> {
        let (kind, rest) = name.split_once("://")?;
        let media = self.media.get(&kind.to_lowercase())?;
        Some((media.clone(), rest))
    }

    /// プラグインの加えたストレージでの名前なら、`ask` で尋ねる。
    fn ask_media<T>(&mut self, name: &str, ask: impl FnOnce(&dyn Media, &str) -> T) -> Option<T> {
        let (media, rest) = self.split_media(name)?;
        Some(engine().storage.lend(self, || ask(&*media, rest)))
    }

    /// 小文字の完全な名前にする。プラグインの加えたストレージでは、大文字と小文字を区別することがある。
    pub fn normalize(&self, name: &str) -> String {
        let name = name.replace('\\', "/");
        if self.split_media(&name).is_some() {
            return collapse(&name);
        }
        let name = name.to_lowercase();
        if let Some(rest) = name.strip_prefix(COMPRESSED_ROOT) {
            return format!(
                "{COMPRESSED_ROOT}{}",
                if rest.is_empty() {
                    String::new()
                } else {
                    self.normalize(rest)
                }
            );
        }
        if name.starts_with(DOCUMENT_ROOT) || name.starts_with(PHOTOSHOP_ROOT) {
            return name;
        }
        let (container, inner) = match name.split_once('>') {
            Some((container, inner)) => (container, Some(inner)),
            None => (name.as_str(), None),
        };
        let container = if container.contains("://") {
            collapse(container)
        } else if container.as_bytes().get(1) == Some(&b':') {
            let (drive, rest) = container.split_at(1);
            collapse(&format!(
                "file://./{drive}/{}",
                rest.trim_start_matches([':', '/'])
            ))
        } else if inner.is_none() && self.current.contains('>') {
            let (archive, folder) = self.current.split_once('>').unwrap_or_default();
            return format!("{archive}>{}", collapse_path(&format!("{folder}{container}")));
        } else {
            let folder = self.current.split('>').next().unwrap_or_default();
            collapse(&format!("{}{container}", folder_name(folder)))
        };
        match inner {
            Some(inner) => format!("{container}>{}", collapse_path(inner)),
            None => container,
        }
    }

    /// 実際のファイルの候補。前にあるほうを優先する。
    fn places(&self, normalized: &str) -> Vec<Place<'_>> {
        if let Some(rest) = normalized.strip_prefix(GAME_ROOT) {
            vec![
                Place::Local(self.writable.join(rest)),
                Place::Game(&*self.game, rest.into()),
            ]
        } else if let Some(rest) = normalized.strip_prefix(USER_ROOT) {
            vec![Place::Local(self.writable.join("user").join(rest))]
        } else if let Some((index, rest)) = normalized
            .strip_prefix(GRANTED_ROOT)
            .and_then(|rest| rest.split_once('/'))
        {
            let granted = index
                .parse::<usize>()
                .ok()
                .and_then(|index| self.granted.get(index));
            // 名前の次に続くのは、選んだフォルダーの中のもの。
            let inside = rest.split_once('/').map(|(_, inside)| inside);
            granted
                .map(|path| Place::Local(inside.map_or_else(|| path.clone(), |inside| path.join(inside))))
                .into_iter()
                .collect()
        } else {
            Vec::new()
        }
    }

    /// 利用者が選んだファイルを、スクリプトから使えるようにして、その名前を返す。
    pub fn grant(&mut self, path: &Path) -> String {
        let index = self
            .granted
            .iter()
            .position(|known| known == path)
            .unwrap_or_else(|| {
                self.granted.push(path.into());
                self.granted.len() - 1
            });
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        format!("{GRANTED_ROOT}{index}/{name}")
    }

    /// 名前の表す場所のうち、パスのあるもの。
    fn local_path(&self, normalized: &str) -> Option<PathBuf> {
        self.places(normalized).into_iter().find_map(|place| match place {
            Place::Local(path) => Some(path),
            Place::Game(..) => None,
        })
    }

    /// ファイルを選ぶ画面で、始めに開くフォルダー。
    pub fn starting_folder(&self, name: &str) -> Option<PathBuf> {
        match self
            .places(&self.normalize(name))
            .into_iter()
            .find(Place::is_folder)?
        {
            Place::Local(path) => Some(path),
            Place::Game(folder, name) => folder.path(&name),
        }
    }

    /// アーカイブの外にある、実際のファイルの場所。
    pub fn real_path(&mut self, name: &str) -> Option<PathBuf> {
        let found = self.find(name)?;
        match self.file(&found)? {
            Place::Local(path) => Some(path),
            Place::Game(folder, name) => folder.path(&name),
        }
    }

    fn file(&self, normalized: &str) -> Option<Place<'_>> {
        self.places(normalized).into_iter().find(Place::is_file)
    }

    fn archive(&mut self, container: &str) -> Option<Arc<Archive>> {
        if let Some(archive) = self.archives.get(container) {
            return archive.clone();
        }
        let file = self.file(container).and_then(|place| place.open().ok());
        let archive = file
            .and_then(|file| Archive::from_file(file, self.cipher.clone()).ok())
            .map(Arc::new);
        self.archives.insert(container.into(), archive.clone());
        archive
    }

    fn exists_exactly(&mut self, normalized: &str) -> bool {
        match normalized.split_once('>') {
            Some((container, inner)) => self
                .archive(container)
                .is_some_and(|archive| archive.find(inner).is_some()),
            None => self.file(normalized).is_some(),
        }
    }

    /// 自動検索パスも含めて探し、完全な名前を返す。
    pub fn find(&mut self, name: &str) -> Option<String> {
        if name.is_empty() {
            return None;
        }
        let normalized = self.normalize(name);
        if let Some(exists) = self.ask_media(&normalized, |media, name| media.exists(name)) {
            return exists.then_some(normalized);
        }
        if let Some(rest) = normalized.strip_prefix(COMPRESSED_ROOT) {
            return self.find(rest).map(|found| format!("{COMPRESSED_ROOT}{found}"));
        }
        if normalized.starts_with(DOCUMENT_ROOT) {
            return self.document_part(&normalized).map(|_| normalized);
        }
        if normalized.starts_with(PHOTOSHOP_ROOT) {
            let (psd, path) = self.photoshop_part(&normalized)?;
            return photoshop::find(&psd, path).is_some().then_some(normalized);
        }
        if self.exists_exactly(&normalized) {
            return Some(normalized);
        }
        let file = file_name(&normalized).to_string();
        let files = self.auto_files();
        files
            .get(&file)
            .or_else(|| {
                files
                    .get(&format!("{DIRECT3D_MODEL_PREFIX}{file}"))
                    .filter(|_| file.ends_with(".psb"))
            })
            .cloned()
    }

    fn auto_files(&mut self) -> &HashMap<String, String> {
        if self.auto_files.is_none() {
            let mut files = HashMap::new();
            for folder in self.auto_paths.clone() {
                self.add_files(&folder, &mut files);
            }
            self.auto_files = Some(files);
        }
        self.auto_files.as_ref().expect("直前に作成した一覧")
    }

    fn add_files(&mut self, folder: &str, files: &mut HashMap<String, String>) {
        for file in self.list(folder) {
            let full = format!("{folder}{file}");
            files.insert(file.to_lowercase(), full);
        }
    }

    /// フォルダーの直下にあるファイルの名前。小文字にそろえる。
    pub fn list(&mut self, folder: &str) -> Vec<String> {
        let folder = self.normalize(folder);
        if let Some(files) = self.ask_media(&folder, |media, folder| media.list(folder)) {
            return files;
        }
        if folder.starts_with(PHOTOSHOP_ROOT) {
            let part = self.photoshop_part(&folder);
            return part.map_or_else(Vec::new, |(psd, path)| photoshop::list(&psd, path));
        }
        if let Some((container, prefix)) = folder.split_once('>') {
            let Some(archive) = self.archive(container) else {
                return Vec::new();
            };
            let (parent, start) = prefix.split_at(prefix.len() - file_name(prefix).len());
            let names = archive
                .files_in(parent)
                .iter()
                .filter_map(|name| name.strip_prefix(start));
            return names
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect();
        }
        let mut names = Vec::new();
        for item in self
            .places(&folder)
            .iter()
            .flat_map(Place::items)
            .filter(|item| !item.is_folder)
        {
            names.push(item.name.to_lowercase());
        }
        names.sort();
        names.dedup();
        names
    }

    pub fn add_auto_path(&mut self, folder: &str) {
        let folder = self.normalize(folder);
        if self.auto_paths.contains(&folder) {
            self.auto_paths.retain(|path| *path != folder);
            self.auto_files = None;
        } else if let Some(mut files) = self.auto_files.take() {
            // 後に加えたものを優先するので、いまの一覧に重ねるだけでよい。
            self.add_files(&folder, &mut files);
            self.auto_files = Some(files);
        }
        self.auto_paths.push(folder);
    }

    pub fn remove_auto_path(&mut self, folder: &str) {
        let folder = self.normalize(folder);
        self.auto_paths.retain(|path| *path != folder);
        self.auto_files = None;
    }

    /// 変わったかもしれないファイルの一覧を、次に使うときに作り直す。
    pub fn refresh(&mut self) {
        self.auto_files = None;
    }

    pub fn open(&mut self, name: &str) -> io::Result<Box<dyn ReadSeek>> {
        let found = self.find(name).ok_or_else(|| not_found(name))?;
        if let Some(bytes) = self.ask_media(&found, |media, name| media.read(name)) {
            return Ok(Self::open_bytes(bytes?));
        }
        if let Some(rest) = found.strip_prefix(COMPRESSED_ROOT) {
            let bytes = self.read(rest)?;
            return Ok(Self::open_bytes(decompress(bytes)?));
        }
        if found.starts_with(DOCUMENT_ROOT) {
            let part = self.document_part(&found).ok_or_else(|| not_found(name))?;
            return Ok(Self::open_bytes(part.bytes().to_vec()));
        }
        if let Some((psd, path)) = self.photoshop_part(&found) {
            let layer = photoshop::find(&psd, path).ok_or_else(|| not_found(name))?;
            let file = photoshop::picture_file(&psd, layer)?.ok_or_else(|| not_found(name))?;
            return Ok(Self::open_bytes(file));
        }
        if let Some((container, inner)) = found.split_once('>') {
            let archive = self.archive(container).ok_or_else(|| not_found(name))?;
            let entry = archive.find(inner).ok_or_else(|| not_found(name))?;
            return Ok(Box::new(archive.reader(entry)?));
        }
        let place = self.file(&found).ok_or_else(|| not_found(name))?;
        Ok(Box::new(io::BufReader::new(place.open()?)))
    }

    pub fn document(&mut self, name: &str) -> io::Result<Document> {
        let found = self.find(name).ok_or_else(|| not_found(name))?;
        if let Some(at) = self.documents.iter().position(|(name, _)| *name == found) {
            self.documents[at..].rotate_left(1);
        } else {
            let bytes = decompress(self.read(&found)?)?;
            let document =
                Document::new(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if self.documents.len() == KEPT_DOCUMENTS {
                self.documents.remove(0);
            }
            self.documents.push((found, document));
        }
        Ok(self.documents.last().expect("直前に加えた PSB").1.clone())
    }

    /// `psb://` で始まる名前の表す内容。
    fn document_part(&mut self, name: &str) -> Option<Chunk> {
        let (file, part) = name.strip_prefix(DOCUMENT_ROOT)?.split_once('/')?;
        let root = self.document(file).ok()?.root();
        root.as_object()?
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(part))?
            .1
            .as_chunk()
            .cloned()
    }

    /// 続けて読むために開いてある PSD を閉じる。
    pub fn forget_photoshop(&mut self) {
        self.last_photoshop = None;
    }

    /// スクリプトが開いた PSD を、`psd://` でも使えるようにする。
    pub fn share_photoshop(&mut self, name: &str, psd: &Arc<Psd>) {
        self.last_photoshop = None;
        self.shared_photoshops.retain(|_, psd| psd.strong_count() > 0);
        let name = file_name(name).to_lowercase();
        self.shared_photoshops.insert(name, Arc::downgrade(psd));
    }

    /// `psd://` で始まる名前の表す PSD と、その中での名前。
    fn photoshop_part<'a>(&mut self, name: &'a str) -> Option<(Arc<Psd>, &'a str)> {
        let (file, path) = name.strip_prefix(PHOTOSHOP_ROOT)?.split_once('/')?;
        let last = self.last_photoshop.as_ref().filter(|(name, _)| name == file);
        let psd = last
            .map(|(_, psd)| psd.clone())
            .or_else(|| self.shared_photoshops.get(file)?.upgrade())
            .or_else(|| Psd::new(self.read(file).ok()?).ok().map(Arc::new))?;
        self.last_photoshop = Some((file.into(), psd.clone()));
        Some((psd, path))
    }

    /// 実際のフォルダーの直下にあるものの名前と、それがフォルダーかどうか。
    pub fn list_local(&mut self, folder: &str) -> Vec<(String, bool)> {
        let folder = self.normalize(folder);
        let items = self.places(&folder).into_iter().flat_map(|place| place.items());
        items
            .map(|item| (item.name, item.is_folder))
            .collect::<std::collections::BTreeMap<_, _>>()
            .into_iter()
            .collect()
    }

    /// `folder` と、その中のすべてのフォルダーを自動検索パスにする。
    pub fn add_auto_path_recursive(&mut self, folder: &str) {
        let folder = self.normalize(folder);
        let mut folders = vec![folder.clone()];
        if let Some((container, prefix)) = folder.split_once('>') {
            if let Some(archive) = self.archive(container) {
                let inside = archive.folders().filter(|folder| folder.starts_with(prefix));
                folders.extend(inside.map(|folder| format!("{container}>{folder}")));
            }
        } else {
            let mut next = 0;
            while let Some(parent) = folders.get(next).cloned() {
                let children = self
                    .list_local(&parent)
                    .into_iter()
                    .filter(|(_, is_folder)| *is_folder);
                folders.extend(children.map(|(name, _)| format!("{parent}{}/", name.to_lowercase())));
                next += 1;
            }
        }
        folders.sort();
        folders.dedup();
        folders.iter().for_each(|folder| self.add_auto_path(folder));
    }

    /// 小さなファイルの内容を、メモリに読み込む。
    pub fn read(&mut self, name: &str) -> io::Result<Vec<u8>> {
        // 展開したものを、そのまま返す。
        if let Some(found) = self.find(name)
            && let Some(rest) = found.strip_prefix(COMPRESSED_ROOT)
            && self.split_media(&found).is_none()
        {
            return decompress(self.read(rest)?);
        }
        let mut bytes = Vec::new();
        self.open(name)?.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// 書き込める場所を返す。途中のフォルダーがなければ作る。
    pub fn writable_path(&mut self, name: &str) -> io::Result<PathBuf> {
        let normalized = self.normalize(name);
        let denied = || {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{name} には書き込めません"),
            )
        };
        if normalized.contains('>') {
            return Err(denied());
        }
        let path = self.local_path(&normalized).ok_or_else(denied)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        self.auto_files = None;
        Ok(path)
    }

    /// 途中で失敗しても、元のファイルを壊さずに書き込む。
    pub fn write(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let normalized = self.normalize(name);
        if let Some(result) = self.ask_media(&normalized, |media, name| media.write(name, bytes)) {
            return result;
        }
        let path = self.writable_path(name)?;
        let temporary = path.with_added_extension("writing");
        fs::write(&temporary, bytes)?;
        fs::rename(temporary, path)
    }

    /// 前にあるもの (サムネイルなど) を残して、`offset` から後ろを書き換える。
    pub fn write_at(&mut self, name: &str, offset: u64, bytes: &[u8]) -> io::Result<()> {
        let mut content = self.read(name)?;
        content.resize(offset as usize, 0);
        content.extend_from_slice(bytes);
        self.write(name, &content)
    }

    pub fn is_folder(&mut self, name: &str) -> bool {
        let normalized = self.normalize(name);
        self.places(&normalized).iter().any(Place::is_folder)
    }

    pub fn create_folder(&mut self, name: &str) -> io::Result<()> {
        let path = self.writable_path(name)?;
        fs::create_dir_all(path)
    }

    /// 書き込み用のフォルダーにあるファイルだけを消す。
    pub fn delete(&mut self, name: &str) -> io::Result<()> {
        let path = self.writable_path(name)?;
        fs::remove_file(path)
    }

    pub fn modified(&mut self, name: &str) -> io::Result<std::time::SystemTime> {
        let found = self.find(name).ok_or_else(|| not_found(name))?;
        let container = found.split('>').next().unwrap_or_default();
        self.file(container).ok_or_else(|| not_found(name))?.modified()
    }

    pub fn open_bytes(bytes: Vec<u8>) -> Box<dyn ReadSeek> {
        Box::new(Cursor::new(bytes))
    }
}

/// `種類://場所/` の後ろにある `.` と `..` を取り除く。
fn collapse(name: &str) -> String {
    let Some((scheme, rest)) = name.split_once("://") else {
        return collapse_path(name);
    };
    let (domain, path) = rest.split_once('/').unwrap_or((rest, ""));
    format!("{scheme}://{domain}/{}", collapse_path(path))
}

fn collapse_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let (folders, file) = path.rsplit_once('/').unwrap_or(("", path));
    for part in folders.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    match file {
        "." => {}
        ".." => {
            parts.pop();
        }
        file => {
            parts.push(file);
            return parts.join("/");
        }
    }
    parts.push("");
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_names() {
        let mut storage = Storage::new(Arc::new(LocalFolder::new("game")), "save", None);
        assert_eq!(
            storage.normalize("Data.xp3>System\\A.tjs"),
            "file://./c/game/data.xp3>system/a.tjs"
        );
        assert_eq!(storage.normalize("save/../x/./b.ks"), "file://./c/game/x/b.ks");
        assert_eq!(storage.normalize("C:\\Game\\a"), "file://./c/game/a");
        storage.set_current("data.xp3>");
        assert_eq!(
            storage.normalize("startup.tjs"),
            "file://./c/game/data.xp3>startup.tjs"
        );
    }

    #[test]
    fn splits_names() {
        let name = "file://./c/game/data.xp3>system/a.b.tjs";
        assert_eq!(file_name(name), "a.b.tjs");
        assert_eq!(folder_name(name), "file://./c/game/data.xp3>system/");
        assert_eq!(extension(name), ".tjs");
        assert_eq!(without_extension(name), "a.b");
    }
}
