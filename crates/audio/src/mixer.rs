//! 鳴らしている音声を混ぜて、出力の形にする。

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use crate::{Label, Track, tempo::Tempo, track::Block};

const BLOCK_FRAMES: usize = 1024;
/// 口の動きなどのために残しておく、再生済みの音声の長さ。
const HISTORY_FRAMES: usize = 4096;
/// 音量の変化をならす速さ。1 フレームごとに、残りの差をこの割合だけ縮める。
const GAIN_SMOOTHING: f32 = 0.005;

pub(crate) type StereoFrame = [f32; 2];

struct State {
    track: Track,
    is_playing: bool,
    is_paused: bool,
    has_ended: bool,
    /// 再生する速さを決めるサンプリング周波数。
    frequency: u32,
    /// 音の高さの倍率。
    pitch: f64,
    /// 長さを変えないときは `None`。
    tempo: Option<Tempo>,
    gain: StereoFrame,
    current_gain: StereoFrame,
    block: Block,
    /// `block` の次に読むフレーム。
    index: usize,
    next_label: usize,
    /// 補間に使う 4 フレームと、2 番目からの進み具合。
    window: [StereoFrame; 4],
    fraction: f64,
    passed: Vec<Label>,
    history: Vec<StereoFrame>,
}

/// 鳴らす音声 1 つ。
pub struct Voice(Mutex<State>);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Voice {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.0)
    }

    pub fn play(&self) {
        let mut state = self.state();
        state.is_playing = true;
        state.has_ended = false;
        state.current_gain = state.gain;
    }

    pub fn stop(&self) {
        let mut state = self.state();
        state.is_playing = false;
        state.seek(0);
    }

    pub fn is_playing(&self) -> bool {
        self.state().is_playing
    }

    /// 終わりまで再生したかどうか。1 度だけ真を返す。
    pub fn take_ended(&self) -> bool {
        std::mem::take(&mut self.state().has_ended)
    }

    pub fn set_paused(&self, is_paused: bool) {
        self.state().is_paused = is_paused;
    }

    pub fn set_gain(&self, left: f32, right: f32) {
        self.state().gain = [left, right];
    }

    pub fn set_looping(&self, looping: bool) {
        self.state().track.looping = looping;
    }

    pub fn frequency(&self) -> u32 {
        self.state().frequency
    }

    pub fn set_frequency(&self, frequency: u32) {
        self.state().frequency = frequency;
    }

    /// 音の高さを `pitch` 倍に、長さを `time` 倍にする。
    pub fn set_tempo(&self, pitch: f64, time: f64) {
        let mut state = self.state();
        state.pitch = pitch.clamp(0.1, 10.0);
        // 速く読んで高くした分だけ、先に延ばしておく。
        let length = time.clamp(0.1, 10.0) * state.pitch;
        if state.tempo.as_ref().map_or(1.0, Tempo::length) != length {
            state.tempo = (length != 1.0).then(|| Tempo::new(length, state.track.rate()));
        }
    }

    pub fn rate(&self) -> u32 {
        self.state().track.rate()
    }

    pub fn channels(&self) -> usize {
        self.state().track.channels()
    }

    pub fn total(&self) -> u64 {
        self.state().track.total()
    }

    pub fn position(&self) -> u64 {
        let state = self.state();
        state.block.position + state.index as u64
    }

    pub fn seek(&self, position: u64) {
        let mut state = self.state();
        if state.track.total() == 0 || position < state.track.total() {
            state.seek(position);
        }
    }

    pub fn labels(&self) -> Vec<Label> {
        self.state().track.labels().to_vec()
    }

    /// 前に呼んでから通り過ぎたラベル。
    pub fn take_passed_labels(&self) -> Vec<Label> {
        std::mem::take(&mut self.state().passed)
    }

    pub fn flag(&self, index: usize) -> i32 {
        self.state().track.flags.get(index).copied().unwrap_or(0)
    }

    pub fn set_flag(&self, index: usize, value: i32) {
        if let Some(flag) = self.state().track.flags.get_mut(index) {
            *flag = value;
        }
    }

    /// 今鳴っているところから遡った、音量を変える前の音声。
    pub fn recent(&self, frames: usize) -> Vec<StereoFrame> {
        let state = self.state();
        if !state.is_playing {
            return Vec::new();
        }
        state.history[state.history.len().saturating_sub(frames)..].to_vec()
    }
}

impl State {
    fn seek(&mut self, position: u64) {
        self.track.seek(position);
        self.block = Block {
            position,
            ..Block::default()
        };
        self.index = 0;
        self.next_label = 0;
        self.window = [[0.0; 2]; 4];
        self.fraction = 0.0;
        self.history.clear();
        self.tempo = self
            .tempo
            .take()
            .map(|tempo| Tempo::new(tempo.length(), self.track.rate()));
    }

    fn next_frame(&mut self) -> Option<StereoFrame> {
        let frame = match self.tempo.take() {
            Some(mut tempo) => {
                let frame = tempo.next(|| self.read_frame());
                self.tempo = Some(tempo);
                frame?
            }
            None => self.read_frame()?,
        };
        self.history.push(frame);
        Some(frame)
    }

    fn read_frame(&mut self) -> Option<StereoFrame> {
        if self.index == self.block.frames {
            self.index = 0;
            self.next_label = 0;
            if !self.track.read(&mut self.block, BLOCK_FRAMES) {
                self.block.frames = 0;
                return None;
            }
        }
        while let Some(label) = self.block.labels.get(self.next_label) {
            if label.position > self.block.position + self.index as u64 {
                break;
            }
            self.passed.push(label.clone());
            self.next_label += 1;
        }
        let channels = self.track.channels();
        let samples = &self.block.samples[self.index * channels..];
        self.index += 1;
        Some([samples[0], samples[if channels > 1 { 1 } else { 0 }]])
    }

    fn mix(&mut self, output: &mut [f32], output_rate: u32) {
        let step = f64::from(self.frequency) * self.pitch / f64::from(output_rate);
        for output in output.as_chunks_mut::<2>().0 {
            self.fraction += step;
            while self.fraction >= 1.0 {
                self.fraction -= 1.0;
                let Some(frame) = self.next_frame() else {
                    self.is_playing = false;
                    self.has_ended = true;
                    self.seek(0);
                    return;
                };
                self.window.rotate_left(1);
                self.window[3] = frame;
            }
            for (side, output) in output.iter_mut().enumerate() {
                let [before, start, end, after] = self.window.map(|frame| frame[side]);
                self.current_gain[side] += (self.gain[side] - self.current_gain[side]) * GAIN_SMOOTHING;
                *output +=
                    interpolate(before, start, end, after, self.fraction as f32) * self.current_gain[side];
            }
        }
        let extra = self.history.len().saturating_sub(HISTORY_FRAMES);
        self.history.drain(..extra);
    }
}

/// 3 次のエルミート補間。
fn interpolate(before: f32, start: f32, end: f32, after: f32, position: f32) -> f32 {
    let first = (end - before) * 0.5;
    let second = before - start * 2.5 + end * 2.0 - after * 0.5;
    let third = (after - before) * 0.5 + (start - end) * 1.5;
    ((third * position + second) * position + first) * position + start
}

/// すべての音声を混ぜる。出力は左右交互の 2 チャンネル。
pub struct Mixer {
    rate: u32,
    voices: Mutex<Vec<Weak<Voice>>>,
}

impl Mixer {
    pub fn new(rate: u32) -> Arc<Self> {
        Arc::new(Self {
            rate,
            voices: Mutex::default(),
        })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn add(&self, track: Track) -> Arc<Voice> {
        let voice = Arc::new(Voice(Mutex::new(State {
            frequency: track.rate(),
            pitch: 1.0,
            tempo: None,
            track,
            is_playing: false,
            is_paused: false,
            has_ended: false,
            gain: [1.0; 2],
            current_gain: [1.0; 2],
            block: Block::default(),
            index: 0,
            next_label: 0,
            window: [[0.0; 2]; 4],
            fraction: 0.0,
            passed: Vec::new(),
            history: Vec::new(),
        })));
        let mut voices = lock(&self.voices);
        voices.retain(|voice| voice.strong_count() > 0);
        voices.push(Arc::downgrade(&voice));
        voice
    }

    /// 鳴っているものを、すべて外す。
    pub fn clear(&self) {
        lock(&self.voices).clear();
    }

    pub fn mix(&self, output: &mut [f32]) {
        output.fill(0.0);
        let voices: Vec<_> = lock(&self.voices).iter().filter_map(Weak::upgrade).collect();
        for voice in voices {
            let mut state = voice.state();
            if state.is_playing && !state.is_paused {
                state.mix(output, self.rate);
            }
        }
        output
            .iter_mut()
            .for_each(|sample| *sample = sample.clamp(-1.0, 1.0));
    }
}
