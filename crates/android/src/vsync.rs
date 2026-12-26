//! 画面が書き換わる時刻を、OS から受け取り続ける。

use std::{
    ffi::c_void,
    ptr, thread,
    time::{Duration, Instant},
};

use krkrz_player::DisplayTiming;

/// これより短い間隔や長い間隔は、書き換えの間隔とみなさない。
const PERIODS: std::ops::RangeInclusive<i64> = 4_000_000..=40_000_000;

#[link(name = "android")]
unsafe extern "C" {
    fn ALooper_prepare(options: i32) -> *mut c_void;
    fn ALooper_pollOnce(timeout: i32, file: *mut i32, events: *mut i32, data: *mut *mut c_void) -> i32;
    fn AChoreographer_getInstance() -> *mut c_void;
    // `long` は 64 ビットの端末では 64 ビット。新しい関数は Android 10 からしかない。
    fn AChoreographer_postFrameCallback(
        choreographer: *mut c_void,
        callback: extern "C" fn(i64, *mut c_void),
        data: *mut c_void,
    );
}

struct Watcher {
    choreographer: *mut c_void,
    timing: DisplayTiming,
    last_time: i64,
    last_gap: i64,
}

impl Watcher {
    fn wait_for_next(&mut self) {
        let data = ptr::from_mut(self).cast();
        // SAFETY: `choreographer` はこのスレッドのもので、`data` はプロセスが終わるまで残る。
        unsafe { AChoreographer_postFrameCallback(self.choreographer, on_refresh, data) }
    }
}

/// `CLOCK_MONOTONIC` の時刻を `Instant` にする。
fn instant_of(nanoseconds: i64) -> Instant {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` に書き込むだけ。
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    let ago = now.tv_sec * 1_000_000_000 + now.tv_nsec - nanoseconds;
    Instant::now() - Duration::from_nanos(ago.max(0) as u64)
}

extern "C" fn on_refresh(time: i64, data: *mut c_void) {
    // SAFETY: `data` は `watch` で作った `Watcher` で、このスレッドだけが使う。
    let watcher = unsafe { &mut *data.cast::<Watcher>() };
    let gap = time - watcher.last_time;
    // 知らせが 1 回抜けると間隔が倍になるので、続けて届いた 2 つの短い方を使う。
    let period = gap.min(watcher.last_gap);
    if PERIODS.contains(&period) {
        watcher
            .timing
            .report(instant_of(time), Duration::from_nanos(period as u64));
    }
    watcher.last_time = time;
    watcher.last_gap = gap;
    watcher.wait_for_next();
}

pub fn watch(timing: DisplayTiming) {
    let run = move || {
        // SAFETY: このスレッドでイベントを待つ用意をする。
        let choreographer = unsafe {
            ALooper_prepare(0);
            AChoreographer_getInstance()
        };
        let watcher = Box::leak(Box::new(Watcher {
            choreographer,
            timing,
            last_time: 0,
            last_gap: 0,
        }));
        watcher.wait_for_next();
        loop {
            // SAFETY: 何も受け取らずに、届いた知らせを処理する。
            unsafe { ALooper_pollOnce(-1, ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
        }
    };
    if let Err(error) = thread::Builder::new().name("vsync".into()).spawn(run) {
        eprintln!("画面の書き換えの時刻を調べられません: {error}");
    }
}
