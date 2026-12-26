//! ループ情報に従って、音声を続けて読む。

use crate::{AudioSource, Label, Link, LoopInfo};

pub const FLAG_COUNT: usize = 16;
const MAX_FLAG: i32 = 9999;
/// 行き先が続けて切り替わるだけで進まないときに、諦める回数。
const MAX_JUMPS: usize = 10;
/// なめらかにつなぐ時間の半分。ミリ秒。
const HALF_CROSS_FADE: u64 = 25;

/// ひと続きの音声。途中で位置は飛ばない。
#[derive(Default)]
pub struct Block {
    pub samples: Vec<f32>,
    pub position: u64,
    pub frames: usize,
    pub labels: Vec<Label>,
}

/// ループ情報に従って読む音声。
pub struct Track {
    decoder: Box<dyn AudioSource>,
    info: LoopInfo,
    pub flags: [i32; FLAG_COUNT],
    /// 終わりまで達したら、先頭へ戻る。
    pub looping: bool,
    position: u64,
    /// つなぎ目の混ざった音声と、読んだフレーム数。
    cross_fade: Option<(Vec<f32>, usize)>,
}

impl Track {
    pub fn new(decoder: impl AudioSource + 'static, info: LoopInfo) -> Self {
        Self {
            decoder: Box::new(decoder),
            info,
            flags: [0; FLAG_COUNT],
            looping: false,
            position: 0,
            cross_fade: None,
        }
    }

    pub fn rate(&self) -> u32 {
        self.decoder.rate()
    }

    pub fn channels(&self) -> usize {
        self.decoder.channels()
    }

    pub fn total(&self) -> u64 {
        self.decoder.total()
    }

    pub fn labels(&self) -> &[Label] {
        &self.info.labels
    }

    pub fn seek(&mut self, position: u64) {
        self.position = position;
        self.cross_fade = None;
        self.decoder.seek(position);
    }

    /// 次の音声を `block` に読む。終わりなら `false`。
    pub fn read(&mut self, block: &mut Block, max_frames: usize) -> bool {
        block.samples.clear();
        block.labels.clear();
        let mut jumps = 0;
        loop {
            let link = self.next_link(self.position).cloned();
            if let Some(link) = link.as_ref().filter(|link| link.from == self.position) {
                jumps += 1;
                if jumps >= MAX_JUMPS {
                    return false;
                }
                self.position = link.to;
                if self.cross_fade.is_none() {
                    self.decoder.seek(link.to);
                }
                continue;
            }
            let limit = link.map_or(u64::MAX, |link| self.limit_before(&link)) - self.position;
            let mut frames = limit.min(max_frames as u64) as usize;
            let channels = self.channels();
            block.position = self.position;
            if let Some((samples, used)) = &mut self.cross_fade {
                frames = frames.min(samples.len() / channels - *used);
                block
                    .samples
                    .extend_from_slice(&samples[*used * channels..(*used + frames) * channels]);
                *used += frames;
                if *used * channels == samples.len() {
                    self.cross_fade = None;
                }
            } else {
                frames = self.decoder.read(&mut block.samples, frames);
            }
            if frames == 0 {
                if !self.looping || self.position == 0 {
                    return false;
                }
                self.seek(0);
                continue;
            }
            block.frames = frames;
            self.pass_labels(frames as u64, block);
            self.position += frames as u64;
            return true;
        }
    }

    /// `link` の手前で、読み方が変わる位置。つなぎ目に入っていれば混ぜておく。
    fn limit_before(&mut self, link: &Link) -> u64 {
        if !link.smooth || self.cross_fade.is_some() {
            return link.from;
        }
        let half = u64::from(self.rate()) * HALF_CROSS_FADE / 1000;
        let before = half.min(link.from).min(link.to);
        if link.from - before > self.position {
            return link.from - before;
        }
        let before = (link.from - self.position).min(link.to);
        let mut after = half;
        if self.total() > 0 {
            after = after
                .min(self.total().saturating_sub(link.from))
                .min(self.total().saturating_sub(link.to));
        }
        if let Some(next) = self.info.links.iter().find(|next| next.from >= link.to) {
            after = after.min(next.from - link.to);
        }
        let frames = (before + after) as usize;
        let (mut leaving, mut arriving) = (Vec::new(), Vec::new());
        self.decoder.read(&mut leaving, frames);
        self.decoder.seek(link.to - before);
        self.decoder.read(&mut arriving, frames);
        let channels = self.channels();
        leaving.resize(frames * channels, 0.0);
        arriving.resize(frames * channels, 0.0);
        for (index, (old, new)) in leaving.iter_mut().zip(&arriving).enumerate() {
            let frame = (index / channels) as f32;
            let ratio = if frame < before as f32 {
                frame / before as f32 * 0.5
            } else {
                0.5 + (frame - before as f32) / after as f32 * 0.5
            };
            *old += (new - *old) * ratio;
        }
        self.cross_fade = Some((leaving, 0));
        link.from
    }

    fn next_link(&self, position: u64) -> Option<&Link> {
        self.info
            .links
            .iter()
            .filter(|link| link.from >= position)
            .find(|link| {
                let value = usize::try_from(link.flag)
                    .ok()
                    .and_then(|flag| self.flags.get(flag));
                value.is_none_or(|value| link.condition.holds(*value, link.reference))
            })
    }

    fn pass_labels(&mut self, frames: u64, block: &mut Block) {
        let range = self.position..self.position + frames;
        let passed = self
            .info
            .labels
            .iter()
            .filter(|label| range.contains(&label.position));
        block.labels.extend(passed.cloned());
        for label in &block.labels {
            if let Some((flag, value)) = label
                .name
                .strip_prefix(':')
                .and_then(|expression| self.evaluate(expression))
            {
                self.flags[flag] = value.clamp(0, MAX_FLAG);
            }
        }
    }

    /// `[0]+=1` のような式から、書き換えるフラグと新しい値を求める。
    fn evaluate(&self, expression: &str) -> Option<(usize, i32)> {
        let expression: String = expression.split_whitespace().collect();
        let (flag, operation) = expression.strip_prefix('[')?.split_once(']')?;
        let flag: usize = flag.parse().ok()?;
        let current = *self.flags.get(flag)?;
        let operand = |text: &str| match text.strip_prefix('[') {
            Some(other) => self
                .flags
                .get(other.strip_suffix(']')?.parse::<usize>().ok()?)
                .copied(),
            None => text.parse().ok(),
        };
        let value = match operation {
            "++" => current + 1,
            "--" => current - 1,
            _ => {
                if let Some(rest) = operation.strip_prefix("+=") {
                    current.saturating_add(operand(rest)?)
                } else if let Some(rest) = operation.strip_prefix("-=") {
                    current.saturating_sub(operand(rest)?)
                } else {
                    operand(operation.strip_prefix('=')?)?
                }
            }
        };
        Some((flag, value))
    }
}
