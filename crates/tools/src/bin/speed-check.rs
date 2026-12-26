//! 決まった操作でゲームを動かし、更新にかかる時間と、表示した全画面の要約値を調べる。
//!
//! 時計と乱数は固定する。

use std::{
    cell::{Cell, RefCell},
    hash::Hasher,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use krkrz_core::platform::{Display, Input, MouseButton};
use krkrz_graphics::load::encode_png;
use krkrz_tools::virtual_platform::{VirtualPlatform, in_large_stack, run};
use twox_hash::XxHash64;

const USAGE: &str = "使い方: speed-check <ゲームのフォルダー> <書き込み用のフォルダー> <秒数[:秒=操作]...> [--frames 要約値を書くファイル] [--picture 最後の画面を書く PNG] [--paced]\n\
    操作は、x,y でクリック、rx,y で右クリック、mx,y で移動、out でウィンドウの外への移動です。\n\
    --paced は、最後の操作の後を実際の速さで動かし、別のスレッドの計算が先に終わっている状態で測ります。";
const FRAME_TIME: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// プレイヤーと条件をそろえる。
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

struct Plan {
    end: u64,
    /// 早い順。
    actions: Vec<(u64, Vec<Input>)>,
}

fn inputs(action: &str) -> Option<Vec<Input>> {
    if action == "out" {
        return Some(vec![Input::MouseLeave]);
    }
    let position = action.trim_start_matches(['r', 'm']);
    let (x, y) = position.split_once(',')?;
    let (x, y) = (x.parse().ok()?, y.parse().ok()?);
    let mut inputs = vec![Input::MouseMove { x, y }];
    if !action.starts_with('m') {
        let button = if action.starts_with('r') {
            MouseButton::Right
        } else {
            MouseButton::Left
        };
        inputs.extend([Input::MouseDown { x, y, button }, Input::MouseUp { x, y, button }]);
    }
    Some(inputs)
}

fn plan(text: &str) -> Option<Plan> {
    let milliseconds = |text: &str| Some((text.parse::<f64>().ok()? * 1000.0) as u64);
    let mut parts = text.split(':');
    let end = milliseconds(parts.next()?)?;
    let action = |part: &str| {
        let (time, action) = part.split_once('=')?;
        Some((milliseconds(time)?, inputs(action)?))
    };
    Some(Plan {
        end,
        actions: parts.map(action).collect::<Option<_>>()?,
    })
}

/// 操作で区切った区間ごとの、更新にかかった時間。
struct Meter {
    resumed: Cell<Instant>,
    times: RefCell<Vec<f64>>,
    sum: RefCell<XxHash64>,
    known_frames: Cell<usize>,
    lines: RefCell<String>,
}

impl Meter {
    fn step(&self, platform: &VirtualPlatform) {
        self.times
            .borrow_mut()
            .push(self.resumed.get().elapsed().as_secs_f64() * 1000.0);
        if self.known_frames.replace(platform.frames.get()) == platform.frames.get() {
            return;
        }
        let mut frame = XxHash64::with_seed(0);
        platform
            .last
            .borrow()
            .game
            .pixels
            .iter()
            .for_each(|pixel| frame.write_u32(*pixel));
        self.sum.borrow_mut().write_u64(frame.finish());
        self.lines
            .borrow_mut()
            .push_str(&format!("{} {:016x}\n", platform.time(), frame.finish()));
    }

    fn report(&self, time: u64) {
        let mut times = self.times.take();
        times.sort_by(f64::total_cmp);
        let at = |ratio: f64| {
            times
                .get((times.len() as f64 * ratio) as usize)
                .copied()
                .unwrap_or_default()
        };
        println!(
            "{:5.1} 秒まで {:4} 回  平均 {:6.2} ms  中央 {:6.2}  95% {:6.2}  99% {:6.2}  最長 {:7.1}  要約 {:016x}",
            time as f64 / 1000.0,
            times.len(),
            times.iter().sum::<f64>() / times.len().max(1) as f64,
            at(0.5),
            at(0.95),
            at(0.99),
            times.last().copied().unwrap_or_default(),
            self.sum.borrow().finish(),
        );
    }
}

fn check() -> Result<(), String> {
    let mut arguments = std::env::args_os().skip(1);
    let (game, writable) = (arguments.next().ok_or(USAGE)?, arguments.next().ok_or(USAGE)?);
    let plan = arguments
        .next()
        .and_then(|text| plan(text.to_str()?))
        .ok_or(USAGE)?;
    let (mut frames, mut picture, mut is_paced) = (None, None, false);
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--frames") => frames = Some(PathBuf::from(arguments.next().ok_or(USAGE)?)),
            Some("--picture") => picture = Some(PathBuf::from(arguments.next().ok_or(USAGE)?)),
            Some("--paced") => is_paced = true,
            _ => return Err(USAGE.into()),
        }
    }
    krkrz_tjs2::fix_random(1);
    let meter = Rc::new(Meter {
        resumed: Cell::new(Instant::now()),
        times: RefCell::default(),
        sum: RefCell::new(XxHash64::with_seed(0)),
        known_frames: Cell::default(),
        lines: RefCell::default(),
    });
    let done = Cell::new(0);
    let own_meter = meter.clone();
    let next_inputs = move |platform: &VirtualPlatform| {
        meter.step(platform);
        if is_paced && done.get() == plan.actions.len() {
            std::thread::sleep(FRAME_TIME.saturating_sub(meter.resumed.get().elapsed()));
        }
        let time = platform.time();
        let inputs = match plan.actions.get(done.get()).filter(|(start, ..)| time >= *start) {
            Some((_, inputs)) => {
                meter.report(time);
                done.set(done.get() + 1);
                inputs.clone()
            }
            None => Vec::new(),
        };
        meter.resumed.set(Instant::now());
        (time < plan.end).then_some(inputs)
    };
    let platform = run(
        game.as_ref(),
        writable.as_ref(),
        Box::new(next_inputs),
        Box::new(|_| {}),
    )?;
    own_meter.report(platform.time());
    if let Some(path) = picture {
        let image = platform.last.borrow().joined(Display::default());
        let written = encode_png(&image, false).and_then(|bytes| std::fs::write(&path, bytes));
        written.map_err(|error| error.to_string())?;
    }
    if let Some(path) = frames {
        std::fs::write(&path, &*own_meter.lines.borrow()).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn main() {
    in_large_stack(check);
}
