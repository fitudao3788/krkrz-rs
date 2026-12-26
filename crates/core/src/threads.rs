//! 並列計算に使うスレッドの用意。

use std::sync::LazyLock;

use rayon::{ThreadPool, ThreadPoolBuilder};

/// 1 回の計算は小さく、これより増やすと、起こして待つ時間のほうが長くなる。
const MAX_DRAWING_THREADS: usize = 8;

/// スマートフォンのコアには速いものと遅いものがあり、すべて使うと、遅いコアの分を待つことになる。
const CORES_PER_THREAD: usize = if cfg!(target_os = "android") { 2 } else { 1 };

/// 使えるコアの数。
#[cfg(not(target_os = "android"))]
pub fn core_count() -> usize {
    std::thread::available_parallelism().map_or(2, usize::from)
}

/// 端末のコアの数。Android は、裏にあるアプリや起動の途中のアプリが使えるコアを減らすので、そのときに使える数では決めない。
#[cfg(target_os = "android")]
pub fn core_count() -> usize {
    let cores = std::fs::read_to_string("/sys/devices/system/cpu/possible").unwrap_or_default();
    let last = cores.trim().rsplit(['-', ',']).next();
    last.and_then(|last| last.parse::<usize>().ok())
        .map_or(4, |last| last + 1)
}

/// 描画の計算に、今のスレッドも加わるようにする。加わらないと、小さな計算のたびに眠って待つことになる。
pub fn join_drawing() {
    let count = (core_count() / CORES_PER_THREAD).clamp(2, MAX_DRAWING_THREADS);
    // 先に別のスレッドが使い始めていたら、そのまま使う。
    let _ = ThreadPoolBuilder::new()
        .num_threads(count)
        .use_current_thread()
        .thread_name(|index| format!("draw {index}"))
        .build_global();
}

/// 描画と並行する計算に使うスレッドの数の上限。同時に動くキャラクターの数が目安。
const MAX_BACKGROUND_THREADS: usize = 4;

static BACKGROUND: LazyLock<Option<ThreadPool>> = LazyLock::new(|| {
    let count = (core_count() / 2).clamp(1, MAX_BACKGROUND_THREADS);
    ThreadPoolBuilder::new()
        .num_threads(count)
        .thread_name(|index| format!("back {index}"))
        .build()
        .ok()
});

/// 描画と並行して計算する。描画用のスレッドは使わない。使うと、描画の途中で長い計算に付き合わされる。
pub fn run_in_background(operation: impl FnOnce() + Send + 'static) {
    match &*BACKGROUND {
        Some(pool) => pool.spawn(operation),
        None => operation(),
    }
}
