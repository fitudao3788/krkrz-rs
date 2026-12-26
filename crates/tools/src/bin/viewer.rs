//! ゲームをウィンドウも音も出さずに動かし、画面をブラウザーに見せる。
//!
//! `127.0.0.1` だけで待ち受ける。
//! `/layers` は表示中のレイヤーの一覧、`/log` はログ、`/eval?text=` は式の値を返す。
//! `/run?ms=1000&x=10&y=20&button=left&key=13&wheel=-120` で入力を渡して、その時間だけ進める。

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::mpsc::{Receiver, Sender, channel},
};

use krkrz_core::platform::{Display, Input, MouseButton};
use krkrz_graphics::{Bitmap, load::encode_png};
use krkrz_tools::virtual_platform::{FRAME_MILLISECONDS, VirtualPlatform, in_large_stack, run};

const PAGE: &str = include_str!("viewer.html");

struct Request {
    path: String,
    query: HashMap<String, String>,
    stream: TcpStream,
}

impl Request {
    fn read(stream: TcpStream) -> Option<Self> {
        let mut reader = BufReader::new(stream.try_clone().ok()?);
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let target = line.split(' ').nth(1)?.to_string();
        // 残りのヘッダーは使わない。
        while reader.read_line(&mut line).ok()? > 2 {}
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let pairs = query.split('&').filter_map(|pair| pair.split_once('='));
        let query = pairs
            .map(|(name, value)| (name.to_string(), decode(value)))
            .collect();
        Some(Self {
            path: path.into(),
            query,
            stream,
        })
    }

    fn number(&self, name: &str) -> Option<i32> {
        self.query.get(name)?.parse().ok()
    }

    fn answer(mut self, kind: &str, body: &[u8]) {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            body.len()
        );
        // 相手が先に閉じても、ゲームは続ける。
        let _ = self
            .stream
            .write_all(head.as_bytes())
            .and_then(|()| self.stream.write_all(body));
    }
}

/// `%xx` を元に戻す。
fn decode(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        if *first == b'%'
            && let Some(value) = tail
                .get(..2)
                .and_then(|digits| u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok())
        {
            bytes.push(value);
            rest = &tail[2..];
        } else {
            bytes.push(if *first == b'+' { b' ' } else { *first });
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// 要求された操作を、画面の更新ごとに分ける。
fn inputs(request: &Request) -> VecDeque<Vec<Input>> {
    let mut steps = VecDeque::new();
    if let (Some(x), Some(y)) = (request.number("x"), request.number("y")) {
        steps.push_back(vec![Input::MouseMove { x, y }]);
        steps.push_back(Vec::new());
        let button = match request.query.get("button").map(String::as_str) {
            Some("left") => Some(MouseButton::Left),
            Some("right") => Some(MouseButton::Right),
            Some("middle") => Some(MouseButton::Middle),
            _ => None,
        };
        if let Some(button) = button {
            steps.push_back(vec![Input::MouseDown { x, y, button }]);
            steps.extend([Vec::new(), Vec::new(), Vec::new()]);
            if let (Some(x), Some(y)) = (request.number("to_x"), request.number("to_y")) {
                steps.push_back(vec![Input::MouseMove { x, y }]);
                steps.extend([Vec::new(), Vec::new()]);
                steps.push_back(vec![Input::MouseUp { x, y, button }]);
            } else {
                steps.push_back(vec![Input::MouseUp { x, y, button }]);
            }
        }
        if let Some(delta) = request.number("wheel") {
            steps.push_back(vec![Input::Wheel { x, y, delta }]);
        }
    }
    if let Some(text) = request.query.get("compose") {
        steps.push_back(vec![Input::Compose { text: text.clone() }]);
    }
    if let Some(text) = request.query.get("type") {
        steps.push_back(vec![Input::KeyPress { text: text.clone() }]);
    }
    if let Some(key) = request.number("key").map(|key| key as u16) {
        steps.push_back(vec![Input::KeyDown { key, repeat: false }]);
        steps.extend([Vec::new(), Vec::new(), Vec::new()]);
        steps.push_back(vec![Input::KeyUp { key }]);
    }
    steps
}

/// 画面を縦横に区切り、平均の明るさを文字で表す。`text=1` を指定したときに使う。
fn shades(image: &Bitmap) -> String {
    const STEPS: &[u8] = b" .:-=+*#%@";
    const COLUMNS: i32 = 96;
    const ROWS: i32 = 27;
    let mut output = String::new();
    for row in 0..ROWS {
        for column in 0..COLUMNS {
            let (left, right) = (
                image.width() * column / COLUMNS,
                image.width() * (column + 1) / COLUMNS,
            );
            let (top, bottom) = (image.height() * row / ROWS, image.height() * (row + 1) / ROWS);
            let pixels = (top..bottom).flat_map(|y| &image.row(y)[left as usize..right as usize]);
            let (sum, count) = pixels.fold((0u32, 0u32), |(sum, count), pixel| {
                (sum + ((pixel >> 8) & 0xff), count + 1)
            });
            output.push(STEPS[(sum / count.max(1)) as usize * (STEPS.len() - 1) / 255] as char);
        }
        output.push('\n');
    }
    output
}

struct Session {
    requests: Receiver<Request>,
    logs: Receiver<String>,
    current: RefCell<Option<Request>>,
    inputs: RefCell<VecDeque<Vec<Input>>>,
    steps_left: Cell<u64>,
}

impl Session {
    fn next(&self, platform: &VirtualPlatform) -> Option<Vec<Input>> {
        loop {
            if self.steps_left.get() > 0 {
                self.steps_left.set(self.steps_left.get() - 1);
                return Some(self.inputs.borrow_mut().pop_front().unwrap_or_default());
            }
            if let Some(request) = self.current.take() {
                let image = platform.last.borrow().joined(Display::default());
                if request.query.contains_key("text") {
                    request.answer("text/plain; charset=utf-8", shades(&image).as_bytes());
                } else {
                    request.answer("image/png", &encode_png(&image, false).unwrap_or_default());
                }
            }
            let request = self.requests.recv().ok()?;
            match request.path.as_str() {
                "/run" => {
                    self.inputs.replace(inputs(&request));
                    let steps = request.number("ms").unwrap_or(500).max(0) as u64 / FRAME_MILLISECONDS;
                    self.steps_left.set(steps.max(self.inputs.borrow().len() as u64));
                    self.current.replace(Some(request));
                }
                "/layers" => {
                    let window = krkrz_core::engine().windows.main();
                    let layers = window.map_or(String::new(), |window| window.describe_layers());
                    request.answer("text/plain; charset=utf-8", layers.as_bytes());
                }
                "/log" => {
                    let lines: Vec<String> = self.logs.try_iter().collect();
                    request.answer("text/plain; charset=utf-8", lines.join("\n").as_bytes());
                }
                "/eval" => {
                    let expression = request.query.get("text").cloned().unwrap_or_default();
                    let answer = match krkrz_core::engine().evaluate(&expression) {
                        Ok(value) => value.to_display(),
                        Err(error) => format!("エラー: {error}"),
                    };
                    request.answer("text/plain; charset=utf-8", answer.as_bytes());
                }
                "/quit" => {
                    request.answer("text/plain", b"");
                    return None;
                }
                _ => request.answer("text/html; charset=utf-8", PAGE.as_bytes()),
            }
        }
    }
}

fn serve(listener: TcpListener, requests: Sender<Request>) {
    for stream in listener.incoming().flatten() {
        if let Some(request) = Request::read(stream)
            && requests.send(request).is_err()
        {
            return;
        }
    }
}

fn main() {
    in_large_stack(|| {
        let mut arguments = std::env::args_os().skip(1);
        let usage = "使い方: viewer <ゲームのフォルダー> <書き込み用のフォルダー> [ポート番号]";
        let game = PathBuf::from(arguments.next().ok_or(usage)?);
        let writable = PathBuf::from(arguments.next().ok_or(usage)?);
        let port = arguments
            .next()
            .and_then(|value| value.to_str()?.parse::<u16>().ok())
            .unwrap_or(8790);
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|error| error.to_string())?;
        println!("http://127.0.0.1:{port}/");
        let (request_sender, requests) = channel();
        std::thread::spawn(move || serve(listener, request_sender));
        let (log_sender, logs) = channel();
        let session = Session {
            requests,
            logs,
            current: RefCell::default(),
            inputs: RefCell::default(),
            steps_left: Cell::new(1),
        };
        let log = Box::new(move |line: &str| {
            // 終了の途中で受け手がいなくなっても構わない。
            let _ = log_sender.send(line.to_string());
        });
        run(
            &game,
            &writable,
            Box::new(move |platform| session.next(platform)),
            log,
        )
        .map(drop)
    });
}
