//! 更新を、画面の書き換えに合わせる。

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// 書き換えの直後に更新を始めて、次の書き換えまでの時間を残す。
const AFTER_REFRESH: Duration = Duration::from_millis(1);

#[derive(Clone, Copy)]
struct Refresh {
    at: Instant,
    period: Duration,
}

/// 画面が書き換わる時刻。知らせる OS がなければ、何も変えない。
#[derive(Clone, Default)]
pub struct DisplayTiming(Arc<Mutex<Option<Refresh>>>);

impl DisplayTiming {
    /// `at` に画面が書き換わり、その後は `period` ごとに書き換わる。
    pub fn report(&self, at: Instant, period: Duration) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Refresh { at, period });
    }

    /// `interval` ごとの更新を `time` の近くで始めるのに、よい時刻。
    ///
    /// 更新の間隔が書き換えの間隔の整数倍でなければ、合わせると速さが変わるので `time` のまま。
    pub(crate) fn align(&self, time: Instant, interval: Duration) -> Instant {
        let refresh = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let is_multiple = |period| {
            let count = interval.div_duration_f64(period);
            count.round() >= 1.0 && (count - count.round()).abs() < 0.1
        };
        let refresh = refresh.filter(|refresh| is_multiple(refresh.period));
        refresh.map_or(time, |Refresh { at, period }| {
            let first = at + AFTER_REFRESH;
            let periods = time.saturating_duration_since(first).div_duration_f64(period);
            first + period.mul_f64(periods.round())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_keep_the_same_distance_to_the_refresh() {
        let timing = DisplayTiming::default();
        let (start, interval) = (Instant::now(), Duration::from_millis(16));
        assert_eq!(timing.align(start, interval), start);

        let period = Duration::from_millis(8);
        timing.report(start, period);
        let first = start + AFTER_REFRESH;
        for jitter in [-3, 0, 3] {
            let time = first + period * 2;
            let time = if jitter < 0 {
                time - Duration::from_millis(3)
            } else {
                time + Duration::from_millis(jitter as u64)
            };
            assert_eq!(timing.align(time, interval), first + period * 2);
        }

        // 画面の書き換えが更新より遅いときは、合わせない。
        timing.report(start, interval * 2);
        let time = first + Duration::from_millis(5);
        assert_eq!(timing.align(time, interval), time);
    }
}
