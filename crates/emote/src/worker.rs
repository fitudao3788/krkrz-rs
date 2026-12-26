//! モデルの計算を、別のスレッドで先に進める。

use std::{
    cell::{Cell, RefCell},
    sync::mpsc::{Receiver, channel},
};

use eluna::EmoteRuntime;
use krkrz_core::threads::run_in_background;
use krkrz_tjs2::{Error, Result};

type Outcome = std::result::Result<EmoteRuntime, String>;

fn advance(mut runtime: EmoteRuntime, ticks: f32) -> Outcome {
    let result = if ticks > 0.0 {
        runtime.progress_ticks(ticks)
    } else {
        runtime.rebuild_scene()
    };
    result.map(|()| runtime).map_err(|error| error.to_string())
}

/// 実際に `ticks` だけ進んだ後の、次に計算する時間と、新しい `lead`。
fn predict(lead: f32, ticks: f32) -> (f32, f32) {
    let lead = lead - ticks;
    let step = (ticks.min(LONGEST_STEP) - lead).max(0.0);
    (step, lead + step)
}

enum Stage {
    Ready(Box<EmoteRuntime>),
    Running(Receiver<Outcome>),
    Failed,
}

/// 1 コマで先に進める時間の上限。止まりがちなときに、進みすぎないようにする。
const LONGEST_STEP: f32 = 2.0;

/// 計算には 1 コマ分に近い時間がかかるので、描いた直後に次のコマの分を始めておく。
/// 次のコマまでの時間は、今回と同じと見込む。見込みとの差は、その次のコマで合わせる。
/// ほかの操作は、計算が終わるのを待ってから行う。
pub struct Worker {
    stage: RefCell<Stage>,
    /// まだ進めていない時間。
    pending: Cell<f32>,
    /// 実際の時間より先に進めた分。遅れていれば負。
    lead: Cell<f32>,
    /// 値が変わり、形を計算し直す必要がある。
    is_stale: Cell<bool>,
    /// 遅れて見せてはいけない。
    is_urgent: Cell<bool>,
}

impl Worker {
    pub fn new(runtime: EmoteRuntime) -> Self {
        Self {
            stage: RefCell::new(Stage::Ready(runtime.into())),
            pending: Cell::default(),
            lead: Cell::default(),
            is_stale: Cell::new(true),
            is_urgent: Cell::new(true),
        }
    }

    fn finish(&self) -> Result<()> {
        let mut stage = self.stage.borrow_mut();
        let outcome = match std::mem::replace(&mut *stage, Stage::Failed) {
            Stage::Running(receiver) => receiver
                .recv()
                .unwrap_or_else(|_| Err("モデルの計算が異常終了しました".into())),
            Stage::Ready(runtime) => {
                *stage = Stage::Ready(runtime);
                return Ok(());
            }
            Stage::Failed => return Err(Error::message("モデルの計算に失敗しています")),
        };
        *stage = Stage::Ready(outcome.map_err(Error::message)?.into());
        Ok(())
    }

    pub fn read<T>(&self, operation: impl FnOnce(&EmoteRuntime) -> T) -> Result<T> {
        self.finish()?;
        match &*self.stage.borrow() {
            Stage::Ready(runtime) => Ok(operation(runtime)),
            _ => unreachable!("計算は終わっている"),
        }
    }

    pub fn change<T>(&self, operation: impl FnOnce(&mut EmoteRuntime) -> T) -> Result<T> {
        self.finish()?;
        self.is_stale.set(true);
        match &mut *self.stage.borrow_mut() {
            Stage::Ready(runtime) => Ok(operation(runtime)),
            _ => unreachable!("計算は終わっている"),
        }
    }

    /// 次に描くときに、いまの値の形を見せる。
    pub fn hurry(&self) {
        self.is_urgent.set(true);
    }

    pub fn progress(&self, ticks: f32) {
        self.pending.set(self.pending.get() + ticks);
    }

    fn start(&self, ticks: f32) -> Result<Receiver<Outcome>> {
        self.finish()?;
        let Stage::Ready(runtime) = self.stage.replace(Stage::Failed) else {
            unreachable!("計算は終わっている")
        };
        let (sender, receiver) = channel();
        self.is_stale.set(false);
        run_in_background(move || {
            // 受け手がないのは、待たずに捨てられたとき。
            let _ = sender.send(advance(*runtime, ticks));
        });
        Ok(receiver)
    }

    /// `operation` で描き、次のコマの計算を始める。
    pub fn draw(&self, operation: impl FnOnce(&EmoteRuntime) -> Result<()>) -> Result<()> {
        let ticks = self.pending.take();
        if self.is_urgent.take() || (self.is_stale.get() && ticks == 0.0) {
            let running = self.start((ticks - self.lead.take()).max(0.0))?;
            self.stage.replace(Stage::Running(running));
            return self.read(operation)?;
        }
        self.read(operation)??;
        if ticks > 0.0 {
            let (step, lead) = predict(self.lead.get(), ticks);
            self.lead.set(lead);
            let running = self.start(step)?;
            self.stage.replace(Stage::Running(running));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_present_time() {
        let (mut lead, mut now, mut computed) = (0.0, 0.0, 0.0);
        let mut errors = Vec::new();
        for ticks in [1.0, 1.0, 1.0, 1.25, 1.0, 1.0, 9.0, 1.0, 1.0, 1.0] {
            now += ticks;
            errors.push(computed - now);
            let (step, next) = predict(lead, ticks);
            lead = next;
            computed += step;
        }
        assert_eq!(errors, [-1.0, 0.0, 0.0, -0.25, 0.25, 0.0, -8.0, 1.0, 0.0, 0.0]);
    }
}
