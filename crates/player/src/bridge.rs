//! ウィンドウのスレッドと、ゲームのスレッドの間のやり取り。

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use krkrz_audio::{Mixer, ReadSeek};
use krkrz_core::platform::{
    Display, FileRequest, Frame, Input, MouseButton, Platform, Question, VideoDecoder, Voice, WindowChange,
};
use krkrz_core::registry::{Data, Place};
use krkrz_graphics::load::encode_png;
use winit::{event::TouchPhase, event_loop::EventLoopProxy};

use crate::{options::Check, registry, system::System, timing::DisplayTiming};

const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);
/// 操作と音声を滞らせないように、画面の更新が少なくても、1 秒間にこの回数は動かす。
const SLOWEST_RATE: f64 = 60.0;

/// ゲームからウィンドウへの知らせ。
#[derive(Debug)]
pub enum Message {
    /// 新しい画像が `Shared` にある。
    Frame,
    Window(WindowChange),
    /// ウィンドウの上の位置で表した、指の動き。
    Touch {
        id: u64,
        phase: TouchPhase,
        x: f64,
        y: f64,
    },
    /// 画面のキーボードが隠している、下端からの高さ。
    Cover(u32),
    /// ゲームを初めから動かし直す。
    Restarted,
    /// ゲームが終わった。
    Finished(Result<(), String>),
}

/// ボタンの操作は、その前の移動やほかの操作と別の更新で渡す。
/// 指で触れたときは移動・押す・離すが同時に届くが、ボタンが反応するには、乗った状態と押された状態を順に経る必要がある。
fn batch_length(inputs: &[Input]) -> usize {
    let is_button = |input: &Input| matches!(input, Input::MouseDown { .. } | Input::MouseUp { .. });
    inputs
        .iter()
        .skip(1)
        .position(is_button)
        .map_or(inputs.len(), |position| position + 1)
}

#[derive(Default)]
struct State {
    inputs: Vec<Input>,
    keys: HashSet<u16>,
    cursor: (i32, i32),
    screen: (i32, i32),
    /// 画面が 1 秒間に書き換わる回数。分からなければ 0。
    refresh_rate: f64,
    display: Display,
    is_active: bool,
    frame: Option<Frame>,
}

pub struct Shared {
    state: Mutex<State>,
    /// 画面が隠れて、ゲームも音も止めている。
    is_suspended: AtomicBool,
    resumed: Condvar,
    window: EventLoopProxy<Message>,
    pub timing: DisplayTiming,
}

impl Shared {
    pub fn new(window: EventLoopProxy<Message>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            is_suspended: AtomicBool::default(),
            resumed: Condvar::new(),
            window,
            timing: DisplayTiming::default(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn tell(&self, message: Message) {
        // 送れないのは、ウィンドウ側がもう終わっているとき。
        let _ = self.window.send_event(message);
    }

    pub fn send(&self, input: Input) {
        let mut state = self.state();
        if let Input::MouseMove { x, y } | Input::MouseDown { x, y, .. } | Input::MouseUp { x, y, .. } = input
        {
            state.cursor = (x, y);
        }
        if let Input::Activate(is_active) = input {
            state.is_active = is_active;
        }
        // 細かな移動は、最後の位置だけあればよい。
        if let (Input::MouseMove { .. }, Some(last @ Input::MouseMove { .. })) =
            (&input, state.inputs.last_mut())
        {
            *last = input;
        } else if let (Input::FileDrop(added), Some(Input::FileDrop(paths))) =
            (&input, state.inputs.last_mut())
        {
            // まとめて落としたファイルも、1 つずつ届く。
            paths.extend_from_slice(added);
        } else {
            state.inputs.push(input);
        }
    }

    pub fn set_display(&self, display: Display) {
        self.state().display = display;
    }

    pub fn set_cursor(&self, position: (i32, i32)) {
        self.state().cursor = position;
    }

    /// 1 回の更新で渡す分を取り出す。
    fn take_inputs(&self) -> Vec<Input> {
        let mut state = self.state();
        let count = batch_length(&state.inputs);
        state.inputs.drain(..count).collect()
    }

    pub fn set_key(&self, key: u16, is_down: bool) {
        let mut state = self.state();
        if is_down {
            state.keys.insert(key);
        } else {
            state.keys.remove(&key);
        }
    }

    pub fn is_key_down(&self, key: u16) -> bool {
        self.state().keys.contains(&key)
    }

    /// ウィンドウが操作の対象になっているかどうか。
    pub fn is_active(&self) -> bool {
        self.state().is_active
    }

    pub fn release_keys(&self) {
        self.state().keys.clear();
    }

    pub fn is_suspended(&self) -> bool {
        self.is_suspended.load(Ordering::Relaxed)
    }

    pub fn suspend(&self, is_suspended: bool) {
        let _state = self.state();
        self.is_suspended.store(is_suspended, Ordering::Relaxed);
        self.resumed.notify_all();
    }

    /// 止まっている間は待ち、待った時間を返す。
    fn wait_while_suspended(&self) -> Duration {
        if !self.is_suspended() {
            return Duration::ZERO;
        }
        let started = Instant::now();
        let state = self.resumed.wait_while(self.state(), |_| self.is_suspended());
        drop(state.unwrap_or_else(PoisonError::into_inner));
        started.elapsed()
    }

    pub fn set_screen(&self, width: u32, height: u32) {
        self.state().screen = (width as i32, height as i32);
    }

    pub fn set_refresh_rate(&self, rate: f64) {
        self.state().refresh_rate = rate;
    }

    pub fn take_frame(&self) -> Option<Frame> {
        self.state().frame.take()
    }
}

/// 動いている間の速さ。
#[derive(Default)]
struct Pace {
    steps: Cell<u32>,
    busy: Cell<Duration>,
    longest: Cell<Duration>,
    late: Cell<u32>,
}

impl Pace {
    fn add(&self, busy: Duration) {
        self.steps.set(self.steps.get() + 1);
        self.busy.set(self.busy.get() + busy);
        self.longest.set(self.longest.get().max(busy));
        self.late.set(self.late.get() + u32::from(busy > FRAME_INTERVAL));
    }

    fn restart(&self) {
        self.steps.take();
        self.busy.take();
        self.longest.take();
        self.late.take();
    }

    fn describe(&self) -> String {
        format!(
            "更新 {} 回、平均 {:.2} ms、最長 {:.0} ms、1/60 秒に間に合わなかった回数 {}",
            self.steps.get(),
            self.busy.get().as_secs_f64() * 1000.0 / f64::from(self.steps.get().max(1)),
            self.longest.get().as_secs_f64() * 1000.0,
            self.late.get()
        )
    }
}

pub struct PlayerPlatform {
    shared: Arc<Shared>,
    mixer: Arc<Mixer>,
    /// 止まっていた時間の分だけ、後ろにずらす。
    started: Cell<Instant>,
    next_step: Cell<Instant>,
    interval: Cell<Duration>,
    resumed: Cell<Instant>,
    /// 裏に回ったことを、ゲームに知らせた。
    knows_suspension: Cell<bool>,
    shows_log: bool,
    check: Option<Check>,
    clicked: Cell<usize>,
    /// 確認用に残す、最後に表示した画像。
    shown: RefCell<Option<Frame>>,
    pace: Pace,
    /// 終わった後に動かし直すときの、起動時の指定。
    restart: RefCell<Option<String>>,
    system: Arc<dyn System>,
}

impl PlayerPlatform {
    pub fn new(
        shared: Arc<Shared>,
        mixer: Arc<Mixer>,
        shows_log: bool,
        check: Option<Check>,
        system: Arc<dyn System>,
    ) -> Self {
        let now = Instant::now();
        Self {
            shared,
            mixer,
            started: Cell::new(now),
            next_step: Cell::new(now),
            interval: Cell::new(FRAME_INTERVAL),
            resumed: Cell::new(now),
            knows_suspension: Cell::default(),
            shows_log,
            check,
            clicked: Cell::default(),
            shown: RefCell::default(),
            pace: Pace::default(),
            restart: RefCell::default(),
            system,
        }
    }

    fn save_picture(&self, folder: &Path) {
        let Some(screen) = self
            .shown
            .borrow()
            .as_ref()
            .map(|frame| frame.joined(self.display()))
        else {
            return;
        };
        let path = folder.join(format!("{}.png", self.clicked.get()));
        if let Err(error) = encode_png(&screen, false).and_then(|bytes| std::fs::write(&path, bytes)) {
            eprintln!("{}: {error}", path.display());
        }
    }

    fn advance(&self, check: &Check) {
        let elapsed = self.started.get().elapsed();
        let next = check
            .clicks
            .get(self.clicked.get())
            .filter(|(time, ..)| elapsed >= *time);
        if let Some(folder) = check
            .pictures
            .as_deref()
            .filter(|_| elapsed >= check.duration || next.is_some())
        {
            self.save_picture(folder);
        }
        if elapsed >= check.duration {
            println!("{}", self.pace.describe());
            krkrz_core::engine().terminate();
        }
        if let Some(&(time, x, y)) = next {
            println!("{} 秒 {}", time.as_secs_f64(), self.pace.describe());
            self.pace.restart();
            self.clicked.set(self.clicked.get() + 1);
            let button = MouseButton::Left;
            for input in [
                Input::MouseMove { x, y },
                Input::MouseDown { x, y, button },
                Input::MouseUp { x, y, button },
            ] {
                self.shared.send(input);
            }
        }
    }
}

impl PlayerPlatform {
    pub fn restart_request(&self) -> Option<String> {
        self.restart.take()
    }
}

impl Platform for PlayerPlatform {
    fn open_video(&self, source: Box<dyn ReadSeek>) -> Result<Box<dyn VideoDecoder>, String> {
        krkrz_video::open(source)
    }

    fn mixer(&self) -> Arc<Mixer> {
        self.mixer.clone()
    }

    fn now(&self) -> u64 {
        self.started.get().elapsed().as_millis() as u64
    }

    fn wait(&self) -> Vec<Input> {
        self.pace.add(self.resumed.get().elapsed());
        // 止まる前に 1 度だけ知らせる。
        if self.shared.is_suspended() && !self.knows_suspension.replace(true) {
            return vec![Input::Suspend];
        }
        self.started
            .set(self.started.get() + self.shared.wait_while_suspended());
        self.knows_suspension.set(false);
        let now = Instant::now();
        let interval = self.interval.get();
        let next = self
            .shared
            .timing
            .align(self.next_step.get() + interval, interval);
        if next > now {
            std::thread::sleep(next - now);
            self.next_step.set(next);
        } else {
            // 遅れは取り戻さない。
            self.next_step.set(now);
        }
        self.resumed.set(Instant::now());
        if let Some(check) = &self.check {
            self.advance(check);
        }
        self.shared.take_inputs()
    }

    fn limit_frame_rate(&self, limit: Option<f64>) {
        let refresh_rate = self.shared.state().refresh_rate;
        let rate = limit.map_or(refresh_rate, |limit| limit.min(refresh_rate));
        self.interval
            .set(Duration::from_secs_f64(1.0 / rate.max(SLOWEST_RATE)));
    }

    fn restart(&self, arguments: &str) -> bool {
        self.restart.replace(Some(arguments.into()));
        true
    }

    fn display(&self) -> Display {
        self.shared.state().display
    }

    fn present(&self, frame: &Frame) {
        if self.check.as_ref().is_some_and(|check| check.pictures.is_some()) {
            self.shown.replace(Some(frame.clone()));
        }
        let is_waiting = self.shared.state().frame.replace(frame.clone()).is_some();
        if !is_waiting {
            self.shared.tell(Message::Frame);
        }
    }

    fn change_window(&self, change: WindowChange) {
        // 動かした位置は、OS からの知らせを待たずにスクリプトから見える。
        if let WindowChange::CursorPosition { x, y } = change
            && self.shared.is_active()
        {
            self.shared.set_cursor((x, y));
        }
        self.shared.tell(Message::Window(change));
    }

    fn voices(&self) -> Vec<Voice> {
        krkrz_speech::voices()
    }

    fn speak(&self, voice: &str, text: &str, is_marked_up: bool) -> Result<Vec<u8>, String> {
        krkrz_speech::speak(voice, text, is_marked_up)
    }

    fn log(&self, line: &str) {
        if self.shows_log {
            // 出力先が閉じられていても、ゲームは続ける。
            let _ = writeln!(std::io::stdout(), "{line}");
        }
    }

    fn ask(&self, question: Question, text: &str, caption: &str) -> bool {
        if self.check.is_some() {
            println!("[{question:?}] {caption}: {text}");
            return true;
        }
        self.system.ask(question, text, caption)
    }

    fn select_file(&self, request: &FileRequest) -> Option<PathBuf> {
        if self.check.is_some() {
            None
        } else {
            self.system.select_file(request)
        }
    }

    fn file_roots(&self) -> Vec<PathBuf> {
        self.system.file_roots()
    }

    fn read_registry(&self, place: Place) -> Option<Data> {
        registry::read(place)
    }

    fn touch_device(&self) -> i64 {
        /// 画面に付いた、2 本以上の指で使える装置。
        const TOUCH_SCREEN: i64 = 0x01 | 0x40 | 0x80;
        const MOUSE_AND_WHEEL: i64 = 0x100 | 0x200;
        if cfg!(any(target_os = "android", target_os = "ios")) {
            TOUCH_SCREEN
        } else {
            MOUSE_AND_WHEEL
        }
    }

    fn screen_size(&self) -> (i32, i32) {
        self.shared.state().screen
    }

    fn is_key_down(&self, key: u16) -> bool {
        self.shared.is_key_down(key)
    }

    fn cursor_position(&self) -> (i32, i32) {
        self.shared.state().cursor
    }

    fn open_url(&self, url: &str) {
        if self.check.is_none() {
            self.system.open_url(url);
        }
    }

    fn clipboard_text(&self) -> Option<String> {
        self.system.clipboard_text()
    }

    fn set_clipboard_text(&self, text: &str) {
        self.system.set_clipboard_text(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_button_changes() {
        let (x, y, button) = (1, 2, MouseButton::Left);
        let mut inputs = vec![
            Input::Activate(true),
            Input::MouseMove { x, y },
            Input::MouseDown { x, y, button },
            Input::MouseUp { x, y, button },
            Input::MouseLeave,
        ];
        let mut lengths = Vec::new();
        while !inputs.is_empty() {
            let count = batch_length(&inputs);
            lengths.push(count);
            inputs.drain(..count);
        }
        assert_eq!(lengths, [2, 1, 2]);
    }
}
