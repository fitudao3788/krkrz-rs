//! ウィンドウも音も出さず、実際の時間とは無関係に進む時計で動く環境。

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::Path,
    rc::Rc,
    sync::Arc,
};

use krkrz_audio::{Mixer, ReadSeek};
use krkrz_core::{
    Engine,
    platform::{Frame, Input, Platform, Question, VideoDecoder, WindowChange},
};

use crate::open_game;

pub const FRAME_MILLISECONDS: u64 = 16;
const SAMPLE_RATE: u32 = 48000;

/// 1 回分の画面更新で渡す入力を決める。`None` なら終える。
pub type NextInputs = Box<dyn Fn(&VirtualPlatform) -> Option<Vec<Input>>>;
pub type Log = Box<dyn Fn(&str)>;

pub struct VirtualPlatform {
    mixer: Arc<Mixer>,
    now: Cell<u64>,
    /// 時刻を何度も調べる待ち合わせが終わるよう、調べるたびに少し進める。
    queries: Cell<u32>,
    next_inputs: NextInputs,
    log: Log,
    cursor: Cell<(i32, i32)>,
    keys: RefCell<HashSet<u16>>,
    pub frames: Cell<usize>,
    pub last: RefCell<Frame>,
}

impl VirtualPlatform {
    pub fn time(&self) -> u64 {
        self.now.get()
    }

    fn remember(&self, input: &Input) {
        match *input {
            Input::MouseMove { x, y } | Input::MouseDown { x, y, .. } | Input::MouseUp { x, y, .. } => {
                self.cursor.set((x, y))
            }
            Input::KeyDown { key, .. } => drop(self.keys.borrow_mut().insert(key)),
            Input::KeyUp { key } => drop(self.keys.borrow_mut().remove(&key)),
            _ => {}
        }
    }
}

impl Platform for VirtualPlatform {
    fn has_user(&self) -> bool {
        false
    }

    fn open_video(&self, source: Box<dyn ReadSeek>) -> Result<Box<dyn VideoDecoder>, String> {
        krkrz_video::open_portable(source)
    }

    fn mixer(&self) -> Arc<Mixer> {
        self.mixer.clone()
    }

    fn now(&self) -> u64 {
        self.queries.set(self.queries.get() + 1);
        if self.queries.get().is_multiple_of(1000) {
            self.now.set(self.now.get() + 1);
        }
        self.now.get()
    }

    fn wait(&self) -> Vec<Input> {
        self.now.set(self.now.get() + FRAME_MILLISECONDS);
        // 鳴らさずに、再生位置だけを時計に合わせて進める。
        self.mixer
            .mix(&mut [0.0; (SAMPLE_RATE as u64 * FRAME_MILLISECONDS / 1000 * 2) as usize]);
        let inputs = (self.next_inputs)(self).unwrap_or_else(|| {
            krkrz_core::engine().terminate();
            Vec::new()
        });
        inputs.iter().for_each(|input| self.remember(input));
        inputs
    }

    fn present(&self, frame: &Frame) {
        // 終わる途中の描き直しは、最後の画面として残さない。
        if krkrz_core::engine().is_terminating() {
            return;
        }
        self.frames.set(self.frames.get() + 1);
        self.last.replace(frame.clone());
    }

    fn change_window(&self, change: WindowChange) {
        self.log(&format!("[ウィンドウ] {change:?}"));
    }

    fn log(&self, line: &str) {
        (self.log)(line);
    }

    fn ask(&self, question: Question, text: &str, caption: &str) -> bool {
        self.log(&format!("[{question:?}] {caption}: {text}"));
        true
    }

    fn screen_size(&self) -> (i32, i32) {
        (1920, 1080)
    }

    fn is_key_down(&self, key: u16) -> bool {
        self.keys.borrow().contains(&key)
    }

    fn cursor_position(&self) -> (i32, i32) {
        self.cursor.get()
    }

    fn open_url(&self, url: &str) {
        self.log(&format!("[URL] {url}"));
    }

    fn clipboard_text(&self) -> Option<String> {
        None
    }

    fn set_clipboard_text(&self, _text: &str) {}
}

/// `next_inputs` が終わりを告げるか、ゲームが終わるまで動かす。
pub fn run(
    game: &Path,
    writable: &Path,
    next_inputs: NextInputs,
    log: Log,
) -> Result<Rc<VirtualPlatform>, String> {
    let settings = open_game(game, writable)
        .map_err(|error| error.to_string())?
        .settings();
    let platform = Rc::new(VirtualPlatform {
        mixer: Mixer::new(SAMPLE_RATE),
        now: Cell::default(),
        queries: Cell::default(),
        next_inputs,
        log,
        cursor: Cell::default(),
        keys: RefCell::default(),
        frames: Cell::default(),
        last: RefCell::default(),
    });
    Engine::run(settings, platform.clone())?;
    Ok(platform)
}

/// スクリプトの深い呼び出しに耐える大きさのスタックで動かす。
pub fn in_large_stack(operation: impl FnOnce() -> Result<(), String> + Send + 'static) {
    let runner = std::thread::Builder::new().stack_size(256 << 20).spawn(operation);
    let result = runner
        .map_err(|error| error.to_string())
        .and_then(|runner| runner.join().unwrap_or_else(|_| Err("異常終了しました".into())));
    if let Err(error) = result {
        eprintln!("失敗: {error}");
        std::process::exit(1);
    }
}
