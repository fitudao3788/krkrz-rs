//! 1 つのゲームを動かす本体。スクリプトと同じスレッドだけで使う。

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use krkrz_tjs2::{Error, Host, Object, Result, Str, Value};
use krkrz_xp3::Cipher;

use crate::{
    dialog::Floating,
    events::{EventQueue, report},
    extension::{LibraryLoader, Plugin},
    font::Fonts,
    images::Images,
    log::Log,
    native,
    platform::{Input, Platform, Question},
    plugins, settings,
    storage::{Folder, GAME_ROOT, SharedStorage, Storage, USER_ROOT},
    text,
};

const LOG_FILE: &str = "krkr.console.log";
/// TJS 2.4.28
const TJS_VERSION: i32 = 0x0204_001c;

pub struct Engine {
    pub platform: Rc<dyn Platform>,
    pub storage: SharedStorage,
    pub events: EventQueue,
    pub timers: native::timer::Timers,
    pub windows: native::window::Windows,
    pub dialogs: Floating,
    pub sounds: native::sound::Sounds,
    pub videos: native::video::Videos,
    pub transitions: native::layer::Transitions,
    pub bitmap_owners: native::layer_tree_owner::BitmapOwners,
    pub log: Log,
    pub images: Images,
    pub fonts: Fonts,
    pub arguments: RefCell<HashMap<String, String>>,
    pub plugins: RefCell<Vec<String>>,
    pub executable_name: String,
    /// 別のクレートが提供するプラグイン。
    pub extensions: Vec<Plugin>,
    pub library_loader: Option<LibraryLoader>,
    pub pixel_lender: RefCell<Option<Rc<dyn native::layer::PixelLender>>>,
    pub inputs: RefCell<Vec<Input>>,
    terminating: Cell<bool>,
    failure: RefCell<Option<String>>,
}

thread_local! {
    static ENGINE: RefCell<Option<Rc<Engine>>> = const { RefCell::new(None) };
}

/// 動作中のエンジン。
pub fn engine() -> Rc<Engine> {
    ENGINE.with_borrow(Clone::clone).expect("エンジンは起動中")
}

/// エンジンのないスレッドでは `None`。
pub fn try_engine() -> Option<Rc<Engine>> {
    ENGINE.with_borrow(Clone::clone)
}

pub struct Settings {
    pub game: Arc<dyn Folder>,
    /// セーブデータなどを書き込むフォルダー。
    pub writable: PathBuf,
    /// 起動スクリプトのある場所。
    pub start: String,
    pub cipher: Option<Arc<dyn Cipher>>,
    /// 別のクレートが提供するプラグイン。
    pub extensions: Vec<Plugin>,
    /// Rust で作った代わりのないプラグインに使う。
    pub library_loader: Option<LibraryLoader>,
    /// ゲームの実行ファイルの名前。設定ファイルの名前にも使われる。
    pub executable_name: String,
    pub arguments: HashMap<String, String>,
}

struct ScriptFiles;

impl Host for ScriptFiles {
    fn read_text(&self, name: &str, mode: &str) -> Result<Vec<u16>> {
        let bytes = self.read_binary(name)?;
        Ok(text::decode(
            bytes.get(text::offset(mode) as usize..).unwrap_or_default(),
        )?)
    }

    fn read_binary(&self, name: &str) -> Result<Vec<u8>> {
        Ok(engine().storage.borrow_mut().read(name)?)
    }

    fn write_text(&self, name: &str, mode: &str, content: &[u16]) -> Result<()> {
        self.write_binary(name, mode, &text::encode(content, mode)?)
    }

    fn write_binary(&self, name: &str, mode: &str, bytes: &[u8]) -> Result<()> {
        let engine = engine();
        let mut storage = engine.storage.borrow_mut();
        ok_after!(match text::offset(mode) {
            0 => storage.write(name, bytes)?,
            offset => storage.write_at(name, offset, bytes)?,
        })
    }
}

impl Engine {
    /// ゲームを終わるまで動かす。
    pub fn run(settings: Settings, platform: Rc<dyn Platform>) -> std::result::Result<(), String> {
        let engine = Self::start(settings, platform);
        while !engine.is_terminating() {
            engine.step();
        }
        engine.finish()
    }

    /// 起動スクリプトを実行し終えた状態にする。
    pub fn start(settings: Settings, platform: Rc<dyn Platform>) -> Rc<Self> {
        crate::threads::join_drawing();
        let mut storage = Storage::new(settings.game, settings.writable, settings.cipher);
        storage.set_current(&settings.start);
        let engine = Rc::new(Self {
            platform,
            storage: SharedStorage::new(storage),
            events: EventQueue::default(),
            timers: Default::default(),
            windows: Default::default(),
            dialogs: Default::default(),
            sounds: Default::default(),
            videos: Default::default(),
            transitions: Default::default(),
            bitmap_owners: Default::default(),
            log: Log::default(),
            images: Images::default(),
            fonts: Fonts::default(),
            arguments: RefCell::new(settings.arguments),
            plugins: RefCell::default(),
            executable_name: settings.executable_name,
            extensions: settings.extensions,
            library_loader: settings.library_loader,
            pixel_lender: RefCell::default(),
            inputs: RefCell::default(),
            terminating: Cell::new(false),
            failure: RefCell::default(),
        });
        ENGINE.replace(Some(engine.clone()));
        krkrz_tjs2::initialize();
        krkrz_tjs2::set_host(Rc::new(ScriptFiles));
        krkrz_tjs2::define_condition("version", TJS_VERSION);
        krkrz_tjs2::define_condition("kirikiriz", 1);
        native::register(&krkrz_tjs2::global());
        report(
            plugins::run_script(include_str!("scripts/constants.tjs"), "constants.tjs"),
            "constants",
        );
        engine.apply_log_arguments();
        settings::apply_all(&engine);
        let startup = engine
            .argument("-startup")
            .unwrap_or_else(|| "startup.tjs".into());
        report(engine.execute_storage(&startup, "", None), "startup");
        engine
    }

    pub fn finish(&self) -> std::result::Result<(), String> {
        ENGINE.replace(None);
        self.failure.take().map_or(Ok(()), Err)
    }

    /// 入力の受け取りから画面の更新までを 1 回行う。モーダルウィンドウの待ち合わせでも使う。
    pub fn step(&self) {
        // ゲームが操作を受け取るので、手前に開いたままのものは消す。
        self.windows.close_front();
        let inputs = self.platform.wait().into_iter();
        self.inputs
            .borrow_mut()
            .extend(inputs.filter(|input| match input {
                Input::KeyDown { key, .. } | Input::KeyUp { key } => !self.is_ignored(*key),
                _ => true,
            }));
        self.advance();
    }

    /// 受け取った入力を伝え、時間がたった分だけゲームを進めて、画面を更新する。
    pub fn advance(&self) {
        self.windows.notice_activation(&self.inputs.borrow());
        self.timers.fire(self.platform.now());
        self.sounds.advance(self.platform.now());
        self.videos.advance(self.platform.now());
        self.windows.advance(self.platform.now());
        plugins::advance();
        self.events.deliver(|| self.windows.deliver(self.inputs.take()));
        if self.events.disabled.get() {
            self.inputs
                .borrow_mut()
                .retain(|input| matches!(input, Input::Close | Input::Back));
        } else {
            self.transitions.advance(self.platform.now());
        }
        self.windows.draw();
        self.bitmap_owners.draw();
    }

    pub fn is_terminating(&self) -> bool {
        self.terminating.get()
    }

    pub fn terminate(&self) {
        self.terminating.set(true);
    }

    /// 起動時の指定。
    pub fn argument(&self, name: &str) -> Option<String> {
        self.arguments.borrow().get(name).cloned()
    }

    pub fn set_argument(&self, name: String, value: String) {
        self.arguments.borrow_mut().insert(name.clone(), value);
        settings::apply(self, &name);
    }

    pub fn log(&self, line: &str) {
        self.log.add(line, false);
        self.platform.log(line);
    }

    /// ファイルに残す記録に、いつまでも含める。
    pub fn log_important(&self, line: &str) {
        self.log.add(line, true);
        self.platform.log(line);
    }

    /// これからの記録を、ファイルにも書く。
    pub fn start_log_file(&self, clears: bool) {
        let folder = self
            .log
            .location
            .borrow()
            .clone()
            .unwrap_or_else(|| self.data_path());
        let name = format!("{}/{LOG_FILE}", folder.trim_end_matches(['/', '\\']));
        let path = self.storage.borrow_mut().writable_path(&name);
        if let Err(error) = path.and_then(|path| self.log.start_file(&path, clears)) {
            self.log(&format!("記録をファイルに書けません: {error}"));
        }
    }

    /// エラーが起きたときの設定に従って、記録をファイルに書き始める。
    pub fn log_error(&self) {
        if self.log.starts_on_error.get() {
            self.start_log_file(self.log.clears_on_error.get());
        }
    }

    fn apply_log_arguments(&self) {
        match self.argument("-logerror").as_deref() {
            Some("no") => self.log.starts_on_error.set(false),
            Some("clear") => self.log.clears_on_error.set(true),
            _ => {}
        }
        match self.argument("-forcelog").as_deref() {
            Some("yes") => self.start_log_file(false),
            Some("clear") => self.start_log_file(true),
            _ => {}
        }
    }

    /// セーブデータなどを置く場所。
    pub fn data_path(&self) -> String {
        let path = self
            .argument("-datapath")
            .unwrap_or_else(|| "$(exepath)/savedata".into());
        let folders = [
            ("$(exepath)", GAME_ROOT.to_string()),
            ("$(personalpath)", format!("{USER_ROOT}documents/")),
            ("$(appdatapath)", format!("{USER_ROOT}appdata/")),
            ("$(vistapath)", format!("{USER_ROOT}appdata/")),
            ("$(savedgamespath)", format!("{USER_ROOT}savedgames/")),
        ];
        let path = folders
            .iter()
            .fold(path.replace('\\', "/"), |path, (name, folder)| {
                path.replace(name, folder)
            });
        let path = self.storage.borrow().normalize(&path);
        // 利用者のフォルダーの外は、ゲームのフォルダーの中に置き換える。
        let is_inside = path.starts_with(GAME_ROOT) || path.starts_with(USER_ROOT);
        if is_inside {
            format!("{}/", path.trim_end_matches('/'))
        } else {
            format!("{GAME_ROOT}savedata/")
        }
    }

    /// 続けられないエラーとして終了する。
    pub fn fail(&self, error: &Error) {
        self.failure.borrow_mut().get_or_insert(error.to_string());
        self.platform.ask(Question::Inform, &error.to_string(), "エラー");
        self.terminate();
    }

    pub(crate) fn load(&self, name: &str, mode: &str, is_expression: bool) -> Result<Object> {
        let bytes = self.storage.borrow_mut().read(name)?;
        let bytes = bytes.get(text::offset(mode) as usize..).unwrap_or_default();
        let short = crate::storage::file_name(name);
        if let Some(program) = krkrz_tjs2::load_program(bytes, short)? {
            return Ok(program);
        }
        let source = text::decode(bytes)?;
        if is_expression {
            krkrz_tjs2::compile_expression(&source, short)
        } else {
            krkrz_tjs2::compile(&source, short)
        }
    }

    pub fn execute_storage(&self, name: &str, mode: &str, this: Option<&Object>) -> Result<Value> {
        self.load(name, mode, false)?.invoke(&[], this)
    }

    pub fn evaluate_storage(&self, name: &str, mode: &str, this: Option<&Object>) -> Result<Value> {
        self.load(name, mode, true)?.invoke(&[], this)
    }

    pub fn executable_path(&self) -> String {
        format!("{GAME_ROOT}{}", self.executable_name.to_lowercase())
    }

    /// `path` が、このゲームを動かし直すためのプログラムかどうか。
    pub fn is_own_program(&self, path: &str) -> bool {
        /// 終わるのを待ってからゲームを始める、KAGEX に付いているプログラム。
        const RESTARTER: &str = "restarter.exe";
        let name = path.trim_matches('"').rsplit(['/', '\\', '>']).next();
        let name = name.unwrap_or_default().to_lowercase();
        name == self.executable_name.to_lowercase() || name == RESTARTER
    }

    /// 使わない設定にしたゲームパッドのキーかどうか。
    fn is_ignored(&self, key: u16) -> bool {
        const PAD_KEYS: std::ops::RangeInclusive<u16> = 0x1b0..=0x1df;
        PAD_KEYS.contains(&key)
            && self
                .arguments
                .borrow()
                .get("-joypad")
                .is_some_and(|value| value == "no")
    }

    /// メニューを開いている間のキーは、ゲームには押されていないものとして見せる。
    pub fn is_key_down(&self, key: u16) -> bool {
        !self.windows.is_menu_open() && !self.is_ignored(key) && self.platform.is_key_down(key)
    }

    pub fn evaluate(&self, expression: &str) -> Result<Value> {
        krkrz_tjs2::evaluate(&Str::from(expression), "evaluate", None)
    }
}
