//! 混ぜた音声を、音声の出力装置に送る。

use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
        mpsc::{Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use cpal::{
    ErrorKind, FromSample, I24, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use krkrz_audio::Mixer;

use crate::bridge::Shared;

/// 出力装置が分からないときの周波数。
const DEFAULT_RATE: u32 = 48000;
const SILENT_STEP: Duration = Duration::from_millis(10);
/// 使えない装置を、もう一度試すまでの時間。
const RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// 消音したときに、本来鳴っていた音の大きさを確かめるための記録。
#[derive(Clone, Default)]
pub struct Peak(Arc<AtomicU32>);

impl Peak {
    fn add(&self, samples: &[f32]) {
        let highest = samples
            .iter()
            .fold(self.get(), |highest, sample| highest.max(sample.abs()));
        self.0.store(highest.to_bits(), Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// 出力を始める。装置がなければ、鳴らさずに再生位置だけを進める。`mute` があれば、装置には無音を送る。
/// ゲームが止まっている間は、音声も進めない。
pub fn start(mute: Option<Peak>, shared: Arc<Shared>) -> Arc<Mixer> {
    let config = cpal::default_host()
        .default_output_device()
        .and_then(|device| device.default_output_config().ok());
    let mixer = Mixer::new(config.map_or(DEFAULT_RATE, |config| config.sample_rate()));
    let own_mixer = mixer.clone();
    thread::spawn(move || {
        loop {
            let (failed, failure) = channel();
            match open(&own_mixer, mute.clone(), shared.clone(), failed) {
                // 装置が外れるなどして止まるまで待つ。
                Ok(_stream) => {
                    let _ = failure.recv();
                }
                Err(error) => {
                    eprintln!("音声を出力できません: {error}");
                    run_silently(&own_mixer, RETRY_INTERVAL);
                }
            }
        }
    });
    mixer
}

fn run_silently(mixer: &Mixer, duration: Duration) {
    let started = Instant::now();
    let mut mixed = 0;
    let mut output = Vec::new();
    while started.elapsed() < duration {
        thread::sleep(SILENT_STEP);
        let wanted = (started.elapsed().as_secs_f64() * f64::from(mixer.rate())) as usize;
        output.resize((wanted - mixed) * 2, 0.0);
        mixer.mix(&mut output);
        mixed = wanted;
    }
}

fn open(
    mixer: &Arc<Mixer>,
    mute: Option<Peak>,
    shared: Arc<Shared>,
    failed: Sender<()>,
) -> Result<Stream, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("出力装置がありません")?;
    let supported = device
        .default_output_config()
        .map_err(|error| error.to_string())?;
    let mut config: StreamConfig = supported.config();
    // 装置が変わっても、最初に決めた周波数で混ぜ続ける。
    config.sample_rate = mixer.rate();
    let build = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>,
        SampleFormat::I16 => build::<i16>,
        SampleFormat::U16 => build::<u16>,
        SampleFormat::I24 => build::<I24>,
        SampleFormat::I32 => build::<i32>,
        format => return Err(format!("音声の形式 {format} には対応していません")),
    };
    let stream = build(&device, config, mixer.clone(), mute, shared, failed)?;
    stream.play().map_err(|error| error.to_string())?;
    Ok(stream)
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: StreamConfig,
    mixer: Arc<Mixer>,
    mute: Option<Peak>,
    shared: Arc<Shared>,
    failed: Sender<()>,
) -> Result<Stream, String> {
    let channels = usize::from(config.channels);
    let mut mixed = Vec::new();
    let write = move |output: &mut [T], _: &cpal::OutputCallbackInfo| {
        mixed.resize(output.len() / channels * 2, 0.0);
        if shared.is_suspended() {
            mixed.fill(0.0);
        } else {
            mixer.mix(&mut mixed);
        }
        if let Some(peak) = &mute {
            peak.add(&mixed);
            mixed.fill(0.0);
        }
        spread(&mixed, output, channels);
    };
    let report = move |error: cpal::Error| {
        if !matches!(
            error.kind(),
            ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied
        ) {
            eprintln!("音声の出力が止まりました: {error}");
            let _ = failed.send(());
        }
    };
    device
        .build_output_stream(config, write, report, None)
        .map_err(|error| error.to_string())
}

/// 左右の音声を、装置のチャンネル数に合わせて並べる。
fn spread<T: Sample + FromSample<f32>>(mixed: &[f32], output: &mut [T], channels: usize) {
    for (frame, output) in mixed
        .as_chunks::<2>()
        .0
        .iter()
        .zip(output.chunks_exact_mut(channels))
    {
        if let [only] = output {
            *only = T::from_sample((frame[0] + frame[1]) * 0.5);
            continue;
        }
        for (index, sample) in output.iter_mut().enumerate() {
            *sample = frame
                .get(index)
                .map_or(T::EQUILIBRIUM, |&value| T::from_sample(value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_channel_count() {
        let mixed = [0.5, -0.5, 1.0, 0.0];
        let mut mono = [9.0f32; 2];
        spread(&mixed, &mut mono, 1);
        assert_eq!(mono, [0.0, 0.5]);
        let mut surround = [9.0f32; 8];
        spread(&mixed, &mut surround, 4);
        assert_eq!(surround, [0.5, -0.5, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
    }
}
