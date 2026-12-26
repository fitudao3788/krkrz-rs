//! ゲームのフォルダーを調べ、動かす準備をする。

mod options;

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use krkrz_core::{
    Settings,
    storage::{Folder, LocalFolder, Storage},
};
use krkrz_cxdec::{CxCipher, Parameters, emote_key_candidates};
use krkrz_dll::PluginCipher;
use krkrz_xp3::{Archive, Cipher};

pub use options::Arguments;

const STARTUP_SCRIPT: &str = "startup.tjs";
/// 実行ファイルのうち、プログラムとして調べる大きさ。後ろにアーカイブが結合されていると、とても大きい。
const PROGRAM_LIMIT: u64 = 64 << 20;

#[derive(Clone)]
pub struct Game {
    pub folder: Arc<dyn Folder>,
    /// 利用者が選んだアーカイブか実行ファイル。
    chosen: Option<String>,
    pub writable: PathBuf,
    pub executable_name: String,
    /// 起動スクリプトのある場所。フォルダーなら `/`、アーカイブなら `>` で終わる。
    pub start: String,
    pub arguments: Arguments,
    /// 保護されたファイルの復号。使っていないゲームにはない。
    pub cipher: Option<Arc<dyn Cipher>>,
}

fn has_extension(name: &str, extension: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, found)| found.eq_ignore_ascii_case(extension))
}

fn with_extension(name: &str, extension: &str) -> String {
    format!(
        "{}.{extension}",
        name.rsplit_once('.').map_or(name, |(stem, _)| stem)
    )
}

/// `name` の直下にあるものの名前。
fn names(folder: &dyn Folder, name: &str, is_folder: bool) -> Vec<String> {
    let items = folder
        .items(name)
        .into_iter()
        .filter(|item| item.is_folder == is_folder);
    let mut names: Vec<String> = items.map(|item| item.name).collect();
    names.sort();
    names
}

fn executables(folder: &dyn Folder) -> Vec<String> {
    names(folder, "", false)
        .into_iter()
        .filter(|name| has_extension(name, "exe"))
        .collect()
}

fn read(folder: &dyn Folder, name: &str) -> io::Result<Vec<u8>> {
    let mut content = Vec::new();
    folder.open(name)?.take(PROGRAM_LIMIT).read_to_end(&mut content)?;
    Ok(content)
}

/// 本体が起動時に読み込む `.tpm` のうち、復号の処理を登録するもの。
fn plugin_cipher(folder: &dyn Folder, writable: &Path) -> Option<Arc<dyn Cipher>> {
    let cache = writable.join("savedata/dll");
    ["", "system/", "plugin/"].into_iter().find_map(|place| {
        let files = names(folder, place.trim_end_matches('/'), false);
        files
            .into_iter()
            .filter(|name| has_extension(name, "tpm"))
            .find_map(|name| {
                let stem = Path::new(&name).file_stem()?.to_string_lossy().into_owned();
                let loaded = read(folder, &format!("{place}{name}"))
                    .and_then(|file| PluginCipher::load(&stem, file, Some(cache.clone())));
                let cipher = loaded.unwrap_or_else(|error| {
                    eprintln!("{name} は使えません: {error}");
                    None
                })?;
                Some(Arc::new(cipher) as Arc<dyn Cipher>)
            })
    })
}

/// 起動スクリプトのある場所を、原作と同じ順で探す。`executables` は結合されたアーカイブを調べる実行ファイル。
fn find_start(folder: &dyn Folder, executables: &[String]) -> Option<String> {
    let (files, folders) = (names(folder, "", false), names(folder, "", true));
    let find = |names: &[String], name: &str| {
        names
            .iter()
            .find(|found| found.eq_ignore_ascii_case(name))
            .cloned()
    };
    let is_archive = |name: &&String| {
        folder
            .open(name)
            .is_ok_and(|file| Archive::from_file(file, None).is_ok())
    };
    if let Some(name) = find(&folders, "content-data") {
        return Some(format!("{name}/"));
    }
    if let Some(name) = find(&files, "data.xp3").or_else(|| find(&files, "data.exe")) {
        return Some(format!("{name}>"));
    }
    if let Some(name) = executables.iter().find(is_archive) {
        return Some(format!("{name}>"));
    }
    if let Some(name) = find(&folders, "data") {
        return Some(format!("{name}/"));
    }
    find(&files, STARTUP_SCRIPT).map(|_| String::new())
}

/// ゲームが入っていそうなフォルダーか。
pub fn is_game(folder: &dyn Folder) -> bool {
    find_start(folder, &executables(folder)).is_some()
}

/// `path` はゲームのフォルダーか、その中のアーカイブまたは実行ファイル。
pub fn open_game(path: &Path, writable: &Path) -> io::Result<Game> {
    let is_file = path.is_file();
    let folder = if is_file {
        path.parent().unwrap_or(Path::new(""))
    } else {
        path
    };
    let chosen = path
        .file_name()
        .filter(|_| is_file)
        .map(|name| name.to_string_lossy());
    open_folder(Arc::new(LocalFolder::new(folder)), chosen.as_deref(), writable)
}

/// `chosen` は、`folder` の中で利用者が選んだアーカイブか実行ファイル。
pub fn open_folder(folder: Arc<dyn Folder>, chosen: Option<&str>, writable: &Path) -> io::Result<Game> {
    open_with(folder, chosen, writable, Arguments::default())
}

/// `arguments` は、設定ファイルより優先する指定。
fn open_with(
    folder: Arc<dyn Folder>,
    chosen: Option<&str>,
    writable: &Path,
    mut arguments: Arguments,
) -> io::Result<Game> {
    let chosen_executable = chosen.filter(|name| has_extension(name, "exe"));
    let executables = chosen_executable.map_or_else(|| executables(&*folder), |name| vec![name.to_owned()]);
    let start = match chosen.filter(|_| chosen_executable.is_none()) {
        Some(archive) => Some(format!("{archive}>")),
        None => find_start(&*folder, &executables),
    };
    let start = start.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} に吉里吉里のゲームがありません", folder.title()),
        )
    })?;

    let (mut executable, mut cipher, mut embedded) = (None, None, None);
    for name in executables {
        let content = read(&*folder, &name)?;
        let parameters = Parameters::from_executable(&content).ok();
        let options = options::embedded(&content).map(<[u8]>::to_vec);
        // 設定用などの別の実行ファイルより、本体らしいものを選ぶ。
        if parameters.is_some() || embedded.is_none() && options.is_some() || executable.is_none() {
            executable = Some(name);
            embedded = options;
        }
        if let Some(parameters) = parameters {
            cipher = Some(Arc::new(CxCipher::new(parameters)) as Arc<dyn Cipher>);
            break;
        }
    }
    let executable_name = executable.unwrap_or_else(|| "krkrz.exe".into());
    for extension in ["cfu", "cf"] {
        let name = with_extension(&executable_name, extension);
        let saved = format!("savedata/{name}");
        let candidates = [
            fs::read(writable.join(&saved)),
            read(&*folder, &saved),
            read(&*folder, &name),
        ];
        candidates
            .into_iter()
            .flatten()
            .for_each(|content| arguments.add_lines(&content));
    }
    // `-dlljit=no` で、DLL の命令を機械語にしない。
    krkrz_dll::set_jit(arguments.get("-dlljit") != Some("no"));
    // 対応する方式が実行ファイルになければ、ゲームの復号プラグインを使う。
    let cipher = cipher.or_else(|| plugin_cipher(&*folder, writable));
    arguments.add_lines(&embedded.unwrap_or_default());
    Ok(Game {
        folder,
        chosen: chosen.map(str::to_owned),
        writable: writable.into(),
        executable_name,
        start,
        arguments,
        cipher,
    })
}

impl Game {
    /// 設定ファイルを読み直して、同じゲームを開く。`command_line` の指定を加える。
    pub fn reopen(self, command_line: &str) -> io::Result<Self> {
        let mut arguments = Arguments::default();
        arguments.add_command_line(command_line);
        open_with(self.folder, self.chosen.as_deref(), &self.writable, arguments)
    }

    pub fn storage(&self) -> Storage {
        let mut storage = Storage::new(self.folder.clone(), &self.writable, self.cipher.clone());
        storage.set_current(&self.start);
        storage
    }

    pub fn settings(self) -> Settings {
        let library = read(&*self.folder, "plugin/emoteplayer.dll").unwrap_or_default();
        Settings {
            extensions: vec![krkrz_emote::plugin(emote_key_candidates(&library))],
            library_loader: Some(krkrz_dll::link),
            game: self.folder,
            writable: self.writable,
            start: self.start,
            cipher: self.cipher,
            executable_name: self.executable_name,
            arguments: self.arguments.into_map(),
        }
    }

    /// ゲームのフォルダーにある、開けるアーカイブのすべて。
    pub fn archives(&self) -> Vec<Archive> {
        let names = names(&*self.folder, "", false)
            .into_iter()
            .filter(|name| has_extension(name, "xp3"));
        names
            .filter_map(|name| Archive::from_file(self.folder.open(&name).ok()?, self.cipher.clone()).ok())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::{fs::File, time::SystemTime};

    use krkrz_core::storage::Item;

    use super::*;

    /// スマートフォンのように、一覧と名前だけでファイルを渡すフォルダー。
    struct Listed(LocalFolder);

    impl Folder for Listed {
        fn title(&self) -> String {
            self.0.title()
        }

        fn items(&self, name: &str) -> Vec<Item> {
            self.0.items(name)
        }

        fn open(&self, name: &str) -> io::Result<File> {
            self.0.open(name)
        }

        fn modified(&self, name: &str) -> io::Result<SystemTime> {
            self.0.modified(name)
        }
    }

    #[test]
    fn opens_a_game_without_paths() {
        let root = std::env::temp_dir().join(format!("krkrz-launcher-{}", std::process::id()));
        fs::create_dir_all(root.join("game/Data/System")).unwrap();
        fs::write(root.join("game/Data/Startup.tjs"), "start").unwrap();
        fs::write(root.join("game/Data/System/A.tjs"), "original").unwrap();
        fs::write(root.join("game/Game.exe"), "").unwrap();
        fs::write(root.join("game/Game.cf"), "option=1").unwrap();

        let folder: Arc<dyn Folder> = Arc::new(Listed(LocalFolder::new(root.join("game"))));
        assert!(is_game(&*folder));
        let game = open_folder(folder, None, &root.join("save")).unwrap();
        assert_eq!(
            (game.start.as_str(), game.arguments.get("-option")),
            ("Data/", Some("1"))
        );

        let mut storage = game.storage();
        assert_eq!(storage.read("startup.tjs").unwrap(), b"start");
        assert_eq!(storage.list("system/"), ["a.tjs"]);
        assert!(
            storage.is_folder("SYSTEM/")
                && !storage.is_folder("nothing/")
                && storage.modified("system/a.tjs").is_ok()
        );
        storage.write("system/a.tjs", b"changed").unwrap();
        assert_eq!(storage.read("system/a.tjs").unwrap(), b"changed");
        assert_eq!(
            fs::read(root.join("game/Data/System/A.tjs")).unwrap(),
            b"original"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
