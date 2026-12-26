//! 触れている指の位置と、指やマウスの動く速さを覚える。

use std::collections::VecDeque;

const DEFAULT_THRESHOLD: f64 = 5.0;
/// 速さを求めるのに使う、直前の動きの長さ (ミリ秒) と数。
const HISTORY_MILLISECONDS: u64 = 100;
const HISTORY_COUNT: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

/// 2 本以上の指で行う操作。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gesture {
    Multi,
    Scale {
        start: f64,
        current: f64,
        center: (f64, f64),
        is_first: bool,
    },
    Rotate {
        start: f64,
        current: f64,
        distance: f64,
        center: (f64, f64),
        is_first: bool,
    },
}

pub struct Point {
    pub id: i64,
    pub start: (f64, f64),
    pub position: (f64, f64),
    velocity: Velocity,
    is_scaling: bool,
    is_rotating: bool,
}

pub struct Touches {
    pub points: Vec<Point>,
    pub scale_threshold: f64,
    pub rotate_threshold: f64,
}

impl Default for Touches {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            scale_threshold: DEFAULT_THRESHOLD,
            rotate_threshold: DEFAULT_THRESHOLD,
        }
    }
}

fn difference(from: (f64, f64), to: (f64, f64)) -> (f64, f64) {
    (to.0 - from.0, to.1 - from.1)
}

impl Touches {
    pub fn receive(&mut self, phase: Phase, position: (f64, f64), id: i64, now: u64) -> Vec<Gesture> {
        let mut gestures = Vec::new();
        if phase == Phase::Down {
            self.points.retain(|point| point.id != id);
            let velocity = Velocity::default();
            self.points.push(Point {
                id,
                start: position,
                position,
                velocity,
                is_scaling: false,
                is_rotating: false,
            });
        }
        if phase == Phase::Move && self.points.len() == 2 {
            gestures = self.pinch(position, id);
        }
        if let Some(point) = self.points.iter_mut().find(|point| point.id == id) {
            point.position = position;
            point.velocity.add(now, position);
        }
        if self.points.len() >= 2 {
            gestures.push(Gesture::Multi);
        }
        if phase == Phase::Up {
            self.points.retain(|point| point.id != id);
        }
        gestures
    }

    /// 2 本の指の、間隔と向きの変化を調べる。
    fn pinch(&mut self, position: (f64, f64), id: i64) -> Vec<Gesture> {
        let Some(index) = self.points.iter().position(|point| point.id == id) else {
            return Vec::new();
        };
        let [first, second] = &mut self.points[..] else {
            return Vec::new();
        };
        let (own, other) = if index == 0 {
            (first, second)
        } else {
            (second, first)
        };
        let before = difference(own.start, other.start);
        let after = difference(position, other.position);
        let (start, current) = (before.0.hypot(before.1), after.0.hypot(after.1));
        let center = (
            (other.position.0 + position.0) / 2.0,
            (other.position.1 + position.1) / 2.0,
        );
        let mut gestures = Vec::new();
        // 同じ動きを、両方の指から知らせない。
        if (own.is_scaling || (current - start).abs() > self.scale_threshold) && !other.is_scaling {
            let is_first = !std::mem::replace(&mut own.is_scaling, true);
            gestures.push(Gesture::Scale {
                start,
                current,
                center,
                is_first,
            });
        }
        let (own_moved, other_moved) = (
            difference(own.start, position),
            difference(other.start, other.position),
        );
        let moved = own_moved.0.hypot(own_moved.1) + other_moved.0.hypot(other_moved.1);
        if (own.is_rotating || moved > self.rotate_threshold) && !other.is_rotating {
            let is_first = !std::mem::replace(&mut own.is_rotating, true);
            let (start, angle) = (before.1.atan2(before.0), after.1.atan2(after.0));
            gestures.push(Gesture::Rotate {
                start,
                current: angle,
                distance: current,
                center,
                is_first,
            });
        }
        gestures
    }

    pub fn velocity(&self, id: i64) -> Option<(f64, f64)> {
        self.points.iter().find(|point| point.id == id)?.velocity.get()
    }
}

/// 直前の動きに 2 次の曲線を当てはめて、今の速さを求める。
#[derive(Default)]
pub struct Velocity {
    history: VecDeque<(u64, (f64, f64))>,
}

impl Velocity {
    pub fn add(&mut self, now: u64, position: (f64, f64)) {
        self.history.push_back((now, position));
        while self.history.len() > HISTORY_COUNT
            || self
                .history
                .front()
                .is_some_and(|(time, _)| time + HISTORY_MILLISECONDS < now)
        {
            self.history.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.history.clear();
    }

    /// 1 秒あたりに動く距離。分からなければ `None`。
    pub fn get(&self) -> Option<(f64, f64)> {
        let (last, _) = *self.history.back()?;
        let samples = |axis: fn(&(f64, f64)) -> f64| {
            let samples: Vec<_> = self
                .history
                .iter()
                .map(|(time, position)| (*time as f64 - last as f64, axis(position)))
                .collect();
            slope_at_end(&samples)
        };
        Some((
            samples(|position| position.0)? * 1000.0,
            samples(|position| position.1)? * 1000.0,
        ))
    }
}

/// 時刻 0 での傾き。最小二乗法で求める。
fn slope_at_end(samples: &[(f64, f64)]) -> Option<f64> {
    let sum = |term: &dyn Fn(f64, f64) -> f64| samples.iter().map(|&(t, value)| term(t, value)).sum::<f64>();
    let count = samples.len() as f64;
    let (t1, t2, t3, t4) = (
        sum(&|t, _| t),
        sum(&|t, _| t * t),
        sum(&|t, _| t.powi(3)),
        sum(&|t, _| t.powi(4)),
    );
    let (v0, v1, v2) = (sum(&|_, v| v), sum(&|t, v| t * v), sum(&|t, v| t * t * v));
    let determinant = count * (t2 * t4 - t3 * t3) - t1 * (t1 * t4 - t2 * t3) + t2 * (t1 * t3 - t2 * t2);
    if samples.len() >= 3 && determinant.abs() > 1e-6 {
        return Some(
            (count * (v1 * t4 - t3 * v2) - v0 * (t1 * t4 - t2 * t3) + t2 * (t1 * v2 - t2 * v1)) / determinant,
        );
    }
    let determinant = count * t2 - t1 * t1;
    (determinant.abs() > 1e-6).then(|| (count * v1 - t1 * v0) / determinant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_speed() {
        let mut velocity = Velocity::default();
        assert_eq!(velocity.get(), None);
        for time in (0..=200).step_by(10) {
            velocity.add(time, (time as f64 * 2.0, 5.0));
        }
        let (x, y) = velocity.get().unwrap();
        assert!((x - 2000.0).abs() < 1e-3 && y.abs() < 1e-3);
    }

    #[test]
    fn two_fingers_pinch() {
        let mut touches = Touches::default();
        assert!(touches.receive(Phase::Down, (0.0, 0.0), 1, 0).is_empty());
        assert_eq!(
            touches.receive(Phase::Down, (100.0, 0.0), 2, 10),
            [Gesture::Multi]
        );
        let gestures = touches.receive(Phase::Move, (120.0, 0.0), 2, 20);
        let expected = Gesture::Scale {
            start: 100.0,
            current: 120.0,
            center: (60.0, 0.0),
            is_first: true,
        };
        assert_eq!(gestures[0], expected);
        assert!(matches!(gestures[1], Gesture::Rotate { is_first: true, .. }));
        assert!(matches!(
            touches.receive(Phase::Move, (130.0, 0.0), 2, 30)[0],
            Gesture::Scale { is_first: false, .. }
        ));
        touches.receive(Phase::Up, (130.0, 0.0), 2, 40);
        assert_eq!(touches.points.len(), 1);
    }
}
