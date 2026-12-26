//! `process.dll`。ほかのプログラムを起動し、出力と終わりを受け取る。
//!
//! 起動の前に、利用者に確かめる。

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Child, Command, Stdio},
    rc::{Rc, Weak},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    time::{Duration, Instant},
};

use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value, WeakObject};

use crate::{dialog, engine::engine, events::Priority, platform::Question};

const READY: i32 = 0;
const RUNNING: i32 = 1;
/// 原作が、終わり方の分からないときに使う値。
const UNKNOWN_CODE: i32 = -1;
const CHECK_INTERVAL: Duration = Duration::from_millis(5);

thread_local! {
    static PROCESSES: RefCell<Vec<Weak<Process>>> = const { RefCell::new(Vec::new()) };
    /// 利用者が起動を許したプログラム。
    static ALLOWED: RefCell<HashSet<PathBuf>> = RefCell::default();
}

struct Running {
    child: Child,
    lines: Option<Receiver<String>>,
}

struct Process {
    owner: WeakObject,
    running: RefCell<Option<Running>>,
    line_count: Cell<i32>,
}

impl Native for Process {}

fn is_allowed(program: &PathBuf) -> bool {
    if ALLOWED.with_borrow(|allowed| allowed.contains(program)) {
        return true;
    }
    let text = format!(
        "ゲームが、次のプログラムを起動しようとしています。\n{}\n\n起動しますか？",
        program.display()
    );
    let is_allowed = dialog::ask(Question::YesNo, &text, "プログラムの起動");
    if is_allowed {
        ALLOWED.with_borrow_mut(|allowed| allowed.insert(program.clone()));
    }
    is_allowed
}

#[cfg(windows)]
fn add_arguments(command: &mut Command, text: &str) {
    use std::os::windows::process::CommandExt;
    command.raw_arg(text);
}

/// 空白で区切る。`"` で囲まれた部分は、1 つの引数にする。
#[cfg(not(windows))]
fn add_arguments(command: &mut Command, text: &str) {
    let mut argument: Option<String> = None;
    let mut is_quoted = false;
    for letter in text.chars() {
        match letter {
            '"' => {
                is_quoted = !is_quoted;
                argument.get_or_insert_default();
            }
            letter if letter.is_whitespace() && !is_quoted => {
                command.args(argument.take());
            }
            letter => argument.get_or_insert_default().push(letter),
        }
    }
    command.args(argument);
}

#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_command: &mut Command) {}

/// 引数は、プログラム、その引数、動かすフォルダー。
fn start(call: &Call, folder_index: Option<usize>, reads_output: bool) -> Result<Option<Running>> {
    call.require(1)?;
    if cfg!(target_os = "android") {
        return Ok(None);
    }
    let text = |index: usize| {
        let value = call.given(index).filter(|value| !value.is_void());
        value
            .map(|value| Ok::<_, Error>(value.string()?.to_string()))
            .transpose()
    };
    let name: String = call.get(0)?;
    let program = engine().storage.borrow_mut().real_path(&name);
    let program = program.unwrap_or_else(|| name.into());
    let mut command = Command::new(&program);
    command.envs(super::system_ex::changed_environment());
    if let Some(arguments) = text(1)?.filter(|arguments| !arguments.is_empty()) {
        add_arguments(&mut command, &arguments);
    }
    if let Some(folder) = folder_index.map(text).transpose()?.flatten() {
        command.current_dir(folder);
    }
    if !is_allowed(&program) {
        return Ok(None);
    }
    if reads_output {
        hide_console(&mut command);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            engine().log(&format!("{} を起動できません: {error}", program.display()));
            return Ok(None);
        }
    };
    let lines = reads_output.then(|| {
        let (sender, lines) = mpsc::channel();
        if let Some(output) = child.stdout.take() {
            send_lines(output, sender.clone());
        }
        if let Some(output) = child.stderr.take() {
            send_lines(output, sender);
        }
        lines
    });
    Ok(Some(Running { child, lines }))
}

fn send_lines(output: impl Read + Send + 'static, sender: Sender<String>) {
    let _ = std::thread::Builder::new().name("output".into()).spawn(move || {
        let mut output = BufReader::new(output);
        let mut line = Vec::new();
        while output.read_until(b'\n', &mut line).is_ok_and(|size| size > 0) {
            let text = line.strip_suffix(b"\n").unwrap_or(&line);
            let text = text.strip_suffix(b"\r").unwrap_or(text);
            let text = crate::text::decode(text).unwrap_or_default();
            if sender.send(String::from_utf16_lossy(&text)).is_err() {
                return;
            }
            line.clear();
        }
    });
}

impl Running {
    /// 届いている出力と、すべて届いたかどうか。
    fn take_lines(&self) -> (Vec<String>, bool) {
        let mut taken = Vec::new();
        let Some(lines) = &self.lines else {
            return (taken, true);
        };
        loop {
            match lines.try_recv() {
                Ok(line) => taken.push(line),
                Err(TryRecvError::Empty) => return (taken, false),
                Err(TryRecvError::Disconnected) => return (taken, true),
            }
        }
    }

    /// 終わっていれば、終了コードを返す。
    fn exit_code(&mut self) -> Option<i32> {
        match self.child.try_wait() {
            Ok(status) => status.map(|status| status.code().unwrap_or(UNKNOWN_CODE)),
            Err(_) => Some(UNKNOWN_CODE),
        }
    }
}

impl Process {
    fn execute(self: &Rc<Self>, call: &Call, reads_output: bool) -> Result<Value> {
        self.stop(UNKNOWN_CODE);
        let running = start(call, Some(2), reads_output)?;
        let has_started = running.is_some();
        if has_started {
            self.line_count.set(0);
            self.running.replace(running);
            PROCESSES.with_borrow_mut(|processes| processes.push(Rc::downgrade(self)));
        }
        Ok(has_started.into())
    }

    fn post(&self, name: &'static str, args: Vec<Value>) {
        if let Some(owner) = self.owner.upgrade() {
            engine().events.post(&owner, name, args, Priority::Normal);
        }
    }

    fn stop(&self, code: i32) {
        if let Some(mut running) = self.running.take() {
            let _ = running.child.kill();
            let _ = running.child.wait();
            self.post("onExecuted", vec![code.into()]);
        }
    }

    /// 届いた出力と、終わったことを知らせる。まだ動いていれば真を返す。
    fn poll(&self) -> bool {
        let mut running = self.running.borrow_mut();
        let Some(process) = running.as_mut() else {
            return false;
        };
        // 終わる直前の出力を落とさないよう、終わったかどうかを先に調べる。
        let code = process.exit_code();
        let (lines, has_all) = process.take_lines();
        for line in lines {
            let number = self.line_count.replace(self.line_count.get() + 1);
            self.post("onOutput", vec![number.into(), line.as_str().into()]);
        }
        let Some(code) = code.filter(|_| has_all) else {
            return true;
        };
        *running = None;
        self.post("onExecuted", vec![code.into()]);
        false
    }

    fn interrupt(&self) -> bool {
        let running = self.running.borrow();
        let Some(running) = running.as_ref().filter(|_| cfg!(unix)) else {
            return false;
        };
        let id = running.child.id().to_string();
        let status = Command::new("kill").args(["-INT", &id]).status();
        status.is_ok_and(|status| status.success())
    }
}

/// 起動したプログラムの様子を調べる。
pub fn poll() {
    let processes = PROCESSES.take();
    let running = processes
        .into_iter()
        .filter(|process| process.upgrade().is_some_and(|process| process.poll()));
    let running: Vec<_> = running.collect();
    PROCESSES.with_borrow_mut(|processes| processes.extend(running));
}

/// 終わるまで待ち、出力をまとめて返す。
fn run(call: &Call) -> Result<Value> {
    let timeout: u64 = call.get_or::<i64>(2, 0)?.try_into().unwrap_or(0);
    let result = Object::dictionary();
    let fail = |status: &str, message: &str| {
        result.define("status", status.into());
        result.define("message", message.into());
    };
    let mut lines = Vec::new();
    match start(call, None, true)? {
        None => fail("error", "can't create child process"),
        Some(mut running) => {
            let mut last_output = Instant::now();
            loop {
                let code = running.exit_code();
                let (taken, has_all) = running.take_lines();
                if !taken.is_empty() {
                    last_output = Instant::now();
                    lines.extend(taken);
                }
                if let Some(code) = code.filter(|_| has_all) {
                    result.define("status", "ok".into());
                    result.define("exitcode", code.into());
                    break;
                }
                if timeout > 0 && last_output.elapsed() > Duration::from_millis(timeout) {
                    let _ = running.child.kill();
                    let _ = running.child.wait();
                    fail("timeout", "child process timeout");
                    break;
                }
                std::thread::sleep(CHECK_INTERVAL);
            }
        }
    }
    let lines = lines.iter().map(|line| line.as_str().into()).collect();
    result.define("stdout", Object::array(lines).into());
    Ok(result.into())
}

pub fn register(global: &Object) {
    fn this(call: &Call) -> Result<Rc<Process>> {
        call.native()
    }
    ClassBuilder::new("Process", |object| {
        object.attach(Rc::new(Process {
            owner: object.downgrade(),
            running: RefCell::default(),
            line_count: Cell::default(),
        }))
    })
    .constructor(|_| Ok(Value::Void))
    .method("execute", |call| this(call)?.execute(call, false))
    .method("commandExecute", |call| this(call)?.execute(call, true))
    .method("terminate", |call| {
        this(call)?.stop(call.get_or(0, UNKNOWN_CODE)?);
        Ok(Value::Void)
    })
    .method("sendSignal", |call| Ok(this(call)?.interrupt().into()))
    .method("onExecuted", |_| Ok(Value::Void))
    .method("onOutput", |_| Ok(Value::Void))
    .getter("status", |call| {
        let is_running = this(call)?.running.borrow().is_some();
        Ok(if is_running { RUNNING } else { READY }.into())
    })
    .register(global);
    ClassBuilder::extend(global, "System").static_method("commandExecute", run);
}
