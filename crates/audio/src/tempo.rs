//! 音の高さを保ったまま、長さを変える。
//!
//! 短く切った音声を、波形のよく似た位置でつなぎ直す (WSOLA)。声に向く。

use crate::mixer::StereoFrame;

/// 1 つの切れ端の長さ。ミリ秒。
const PIECE: usize = 12;
/// 似た波形を探す範囲。理想の位置からの前後。ミリ秒。低い声の 1 周期が入る。
const SEARCH: usize = 8;
/// 波形を比べるときに、フレームを間引く間隔。
const COMPARE_STEP: usize = 2;

pub struct Tempo {
    /// 元の何倍の長さにするか。
    length: f64,
    piece: usize,
    search: usize,
    input: Vec<StereoFrame>,
    /// `input` の先頭の、元の音声での位置。
    start: usize,
    /// 元の音声が終わる位置。
    end: Option<usize>,
    /// 直前の切れ端の続きの位置。
    following: usize,
    /// 次の切れ端の理想の位置。
    ideal: f64,
    output: Vec<StereoFrame>,
    used: usize,
}

impl Tempo {
    pub fn new(length: f64, rate: u32) -> Self {
        let frames = |milliseconds: usize| (rate as usize * milliseconds / 1000).max(1);
        Self {
            length,
            piece: frames(PIECE),
            search: frames(SEARCH),
            input: Vec::new(),
            start: 0,
            end: None,
            following: 0,
            ideal: 0.0,
            output: Vec::new(),
            used: 0,
        }
    }

    pub fn length(&self) -> f64 {
        self.length
    }

    /// 次のフレームを返す。`read` から元の音声を読み、終わったら `None`。
    pub fn next(&mut self, mut read: impl FnMut() -> Option<StereoFrame>) -> Option<StereoFrame> {
        if self.used == self.output.len() && !self.make_piece(&mut read) {
            return None;
        }
        self.used += 1;
        Some(self.output[self.used - 1])
    }

    fn make_piece(&mut self, read: &mut impl FnMut() -> Option<StereoFrame>) -> bool {
        let ideal = self.ideal as usize;
        let end = (ideal + self.search).max(self.following) + self.piece;
        while self.start + self.input.len() < end {
            let frame = if self.end.is_none() { read() } else { None };
            if frame.is_none() {
                self.end.get_or_insert(self.start + self.input.len());
            }
            self.input.push(frame.unwrap_or_default());
        }
        if self.end.is_some_and(|end| ideal >= end) {
            return false;
        }

        let next = self.find_similar(ideal);
        let (old, new) = (
            &self.input[self.following - self.start..],
            &self.input[next - self.start..],
        );
        self.output.clear();
        self.used = 0;
        self.output.extend(
            old.iter()
                .zip(new)
                .take(self.piece)
                .enumerate()
                .map(|(index, (old, new))| {
                    let ratio = index as f32 / self.piece as f32;
                    [0, 1].map(|side| old[side] + (new[side] - old[side]) * ratio)
                }),
        );
        self.following = next + self.piece;
        self.ideal += self.piece as f64 / self.length;

        let needed = self
            .following
            .min((self.ideal as usize).saturating_sub(self.search));
        self.input.drain(..(needed - self.start).min(self.input.len()));
        self.start = needed;
        true
    }

    /// `ideal` の近くで、直前の切れ端の続きに最も似ている位置。
    fn find_similar(&self, ideal: usize) -> usize {
        let old = &self.input[self.following - self.start..][..self.piece];
        let first = ideal.saturating_sub(self.search).max(self.start);
        let similarity = |position: usize| {
            let new = &self.input[position - self.start..][..self.piece];
            let mut product = 0.0;
            let mut power = 1e-9;
            for (old, new) in old.iter().zip(new).step_by(COMPARE_STEP) {
                let (old, new) = (old[0] + old[1], new[0] + new[1]);
                product += old * new;
                power += new * new;
            }
            product / f32::sqrt(power)
        };
        // 同じくらい似ているなら、理想の位置を選ぶ。
        let best = (ideal, similarity(ideal));
        let candidates = (first..=ideal + self.search).map(|position| (position, similarity(position)));
        candidates
            .fold(best, |best, candidate| {
                if candidate.1 > best.1 * 1.001 + 1e-6 {
                    candidate
                } else {
                    best
                }
            })
            .0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48000;

    fn stretch(length: f64, source: &[f32]) -> Vec<f32> {
        let mut frames = source.iter().map(|&sample| [sample; 2]);
        let mut tempo = Tempo::new(length, RATE);
        std::iter::from_fn(|| tempo.next(|| frames.next()))
            .map(|frame| frame[0])
            .collect()
    }

    fn crossings(samples: &[f32]) -> usize {
        samples
            .windows(2)
            .filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0)
            .count()
    }

    #[test]
    fn keeps_the_pitch() {
        let tone: Vec<f32> = (0..RATE)
            .map(|index| (index as f32 * 220.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.5)
            .collect();
        for length in [0.5, 0.8, 1.0, 1.6] {
            let output = stretch(length, &tone);
            let seconds = output.len() as f64 / f64::from(RATE);
            assert!((seconds - length).abs() < 0.03, "長さ {length}: {seconds} 秒");
            let pitch = crossings(&output) as f64 / seconds;
            assert!((pitch - 220.0).abs() < 5.0, "長さ {length}: {pitch} Hz");
            // つなぎ目で弱まらない。
            let middle = &output[output.len() / 4..output.len() * 3 / 4];
            let power =
                (middle.iter().map(|sample| sample * sample).sum::<f32>() / middle.len() as f32).sqrt();
            assert!((power - 0.3535).abs() < 0.02, "長さ {length}: 強さ {power}");
        }
    }
}
