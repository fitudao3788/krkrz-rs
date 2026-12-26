//! 動画を再生する `VideoOverlay` クラス。

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
};

use krkrz_audio::Voice;
use krkrz_graphics::{Bitmap, Rect};
use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value, WeakObject};

use super::{layer::Layer, video_mixer::Mixer};
use crate::{
    engine::engine,
    events::{self, Action, report},
    platform::{VideoDecoder, VideoInfo},
};

const MAX_VOLUME: i32 = 100_000;
/// レイヤーに描く `mode`。
const LAYER_MODE: i64 = 1;
/// 色を調整し、レイヤーを重ねて表示する `mode`。
const MIXER_MODE: i64 = 2;

/// `onPeriod` の理由。
#[derive(Clone, Copy)]
enum Period {
    Loop = 0,
    Frame = 1,
    Prepared = 2,
    SegmentLoop = 3,
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Unload,
    Stop,
    Play,
    Pause,
    Ready,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Unload => "unload",
            Self::Stop => "stop",
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Ready => "ready",
        }
    }
}

struct Movie {
    decoder: Box<dyn VideoDecoder>,
    info: VideoInfo,
    voice: Option<Arc<Voice>>,
    /// 復号したが、まだ表示する時刻になっていない画像。
    next: Option<(u64, Bitmap)>,
    shown: Option<Bitmap>,
    /// 再生中なら、位置 0 にあたる時刻。
    origin: Option<i64>,
    /// 再生する速さの倍率。
    rate: f64,
    position: u64,
    is_ended: bool,
}

impl Movie {
    fn frame(&self) -> i64 {
        (self.position as f64 * self.info.frames_per_second / 1000.0).round() as i64
    }

    fn milliseconds(&self, frame: i64) -> u64 {
        if self.info.frames_per_second <= 0.0 {
            0
        } else {
            (frame.max(0) as f64 * 1000.0 / self.info.frames_per_second) as u64
        }
    }

    /// 今 `position` にいるときの、位置 0 にあたる時刻。
    fn origin_for(&self, position: u64, now: u64) -> i64 {
        now as i64 - (position as f64 / self.rate) as i64
    }

    fn set_rate(&mut self, rate: f64, now: u64) {
        let position = self.origin.map_or(self.position, |origin| {
            ((now as i64 - origin).max(0) as f64 * self.rate) as u64
        });
        self.rate = rate;
        if self.origin.is_some() {
            self.origin = Some(self.origin_for(position, now));
        }
        if let Some(voice) = &self.voice {
            voice.set_frequency((f64::from(voice.rate()) * rate) as u32);
        }
    }

    fn play(&mut self, now: u64) {
        if self.origin.is_none() {
            self.origin = Some(self.origin_for(self.position, now));
            if let Some(voice) = &self.voice {
                voice.set_paused(false);
                voice.play();
            }
        }
    }

    fn pause(&mut self) {
        self.origin = None;
        if let Some(voice) = &self.voice {
            voice.set_paused(true);
        }
    }

    fn seek(&mut self, milliseconds: u64, now: u64) {
        self.decoder.seek(milliseconds);
        self.position = milliseconds;
        self.next = None;
        self.is_ended = false;
        if self.origin.is_some() {
            self.origin = Some(self.origin_for(milliseconds, now));
        }
        if let Some(voice) = &self.voice {
            voice.seek(milliseconds * u64::from(voice.rate()) / 1000);
            if self.origin.is_some() {
                voice.play();
            }
        }
    }

    /// 時刻に合う画像まで進める。画像が変わったら `true`。
    fn advance(&mut self, now: u64) -> bool {
        let Some(origin) = self.origin else { return false };
        let position = ((now as i64 - origin).max(0) as f64 * self.rate) as u64;
        let mut is_changed = false;
        while !self.is_ended {
            if self.next.is_none() {
                self.next = self.decoder.read();
            }
            match &self.next {
                None => self.is_ended = position >= self.info.milliseconds || self.info.milliseconds == 0,
                Some((time, _)) if *time > position => break,
                Some(_) => {
                    if let Some((time, image)) = self.next.take() {
                        self.position = time;
                        self.shown = Some(image);
                        is_changed = true;
                    }
                    continue;
                }
            }
            break;
        }
        is_changed
    }
}

pub struct VideoOverlay {
    action: Action,
    object: RefCell<Option<WeakObject>>,
    movie: RefCell<Option<Movie>>,
    status: Cell<Status>,
    mode: Cell<i64>,
    area: Cell<Rect>,
    is_visible: Cell<bool>,
    is_looping: Cell<bool>,
    layers: RefCell<[Value; 2]>,
    volume: Cell<i32>,
    balance: Cell<i32>,
    /// 始めと終わりの番号。
    segment: Cell<Option<(i64, i64)>>,
    period_frame: Cell<i64>,
    last_frame: Cell<i64>,
    is_changed: Cell<bool>,
    /// 再生する速さの倍率。
    rate: Cell<f64>,
    is_silent: Cell<bool>,
    mixer: RefCell<Mixer>,
}

#[derive(Default)]
pub struct Videos(RefCell<Vec<Weak<VideoOverlay>>>);

impl Videos {
    fn all(&self) -> Vec<Rc<VideoOverlay>> {
        self.0.borrow_mut().retain(|video| video.strong_count() > 0);
        self.0.borrow().iter().filter_map(Weak::upgrade).collect()
    }

    pub fn advance(&self, now: u64) {
        self.all().iter().for_each(|video| video.advance(now));
    }

    /// ウィンドウに重ねる動画が変わったかどうか。
    pub fn take_changed(&self) -> bool {
        self.all()
            .iter()
            .fold(false, |changed, video| video.is_changed.take() | changed)
    }

    pub fn is_shown(&self) -> bool {
        self.all().iter().any(|video| video.overlaid().is_some())
    }

    pub fn draw(&self, screen: &mut Bitmap) {
        for video in self.all() {
            if let Some(image) = video.overlaid() {
                if video.mode.get() == MIXER_MODE {
                    video.mixer.borrow().draw(screen, video.area.get(), image);
                } else {
                    Mixer::default().draw(screen, video.area.get(), image);
                }
            }
        }
    }
}

impl Native for VideoOverlay {
    fn invalidate(&self) {
        if let Some(object) = self.owner() {
            engine().events.cancel(&object);
        }
        self.object.replace(None);
        self.release();
        self.layers.take();
        self.action.clear();
    }
}

impl VideoOverlay {
    fn new() -> Rc<Self> {
        let video = Rc::new(Self {
            action: Action::default(),
            object: RefCell::default(),
            movie: RefCell::default(),
            status: Cell::new(Status::Unload),
            mode: Cell::new(0),
            area: Cell::new(Rect::new(0, 0, 320, 240)),
            is_visible: Cell::new(false),
            is_looping: Cell::new(false),
            layers: RefCell::default(),
            volume: Cell::new(MAX_VOLUME),
            balance: Cell::new(0),
            segment: Cell::new(None),
            period_frame: Cell::new(-1),
            last_frame: Cell::new(-1),
            is_changed: Cell::new(false),
            rate: Cell::new(1.0),
            is_silent: Cell::new(false),
            mixer: RefCell::default(),
        });
        engine().videos.0.borrow_mut().push(Rc::downgrade(&video));
        video
    }

    fn owner(&self) -> Option<Object> {
        self.object.borrow().as_ref()?.upgrade()
    }

    fn fire(&self, event: &'static str, args: Vec<Value>, is_posted: bool) {
        if let Some(owner) = self.owner() {
            events::fire(&owner, event, args, is_posted);
        }
    }

    fn set_status(&self, status: Status, is_posted: bool) {
        if self.status.replace(status) != status {
            self.fire("onStatusChanged", vec![status.name().into()], is_posted);
        }
    }

    fn with_movie<T: Default>(&self, operation: impl FnOnce(&mut Movie) -> T) -> T {
        self.movie
            .borrow_mut()
            .as_mut()
            .map(operation)
            .unwrap_or_default()
    }

    /// ウィンドウに直接重ねる画像。
    fn overlaid(&self) -> Option<Bitmap> {
        if !self.is_visible.get() || self.mode.get() == LAYER_MODE {
            return None;
        }
        self.movie.borrow().as_ref()?.shown.clone()
    }

    fn release(&self) {
        if let Some(movie) = self.movie.take() {
            movie.voice.inspect(|voice| voice.stop());
            self.is_changed.set(true);
        }
    }

    fn open(&self, name: &str) -> Result<()> {
        self.close();
        let engine = engine();
        let source = engine.storage.borrow_mut().open(name)?;
        let mut decoder = match engine.platform.open_video(source) {
            Ok(decoder) => decoder,
            Err(error) => {
                engine.log(&format!("{name} を再生できません: {error}"));
                Box::new(Nothing)
            }
        };
        let info = decoder.info();
        let voice = decoder
            .take_audio()
            .map(|track| engine.platform.mixer().add(track));
        let movie = Movie {
            decoder,
            info,
            voice,
            next: None,
            shown: None,
            origin: None,
            rate: 1.0,
            position: 0,
            is_ended: false,
        };
        self.movie.replace(Some(movie));
        self.set_rate(self.rate.get())?;
        self.last_frame.set(-1);
        self.apply_volume();
        self.set_status(Status::Stop, false);
        Ok(())
    }

    fn close(&self) {
        self.release();
        self.set_status(Status::Unload, false);
    }

    fn play(&self) {
        if self.movie.borrow().is_some() {
            let now = engine().platform.now();
            self.with_movie(|movie| {
                if movie.is_ended {
                    movie.seek(0, now);
                }
                movie.play(now);
            });
            self.set_status(Status::Play, false);
        }
    }

    fn pause(&self) {
        if self.movie.borrow().is_some() {
            self.with_movie(Movie::pause);
            self.set_status(Status::Pause, false);
        }
    }

    fn stop(&self) {
        if self.movie.borrow().is_some() {
            self.with_movie(|movie| {
                movie.pause();
                movie.seek(0, 0);
            });
            self.set_status(Status::Stop, false);
        }
    }

    /// 最初の画像を用意し、表示しないまま待つ。
    fn prepare(&self) {
        self.with_movie(|movie| {
            movie.seek(0, 0);
            movie.next = movie.decoder.read();
        });
        self.set_status(Status::Ready, true);
        self.fire("onPeriod", vec![(Period::Prepared as i64).into()], true);
    }

    fn seek_frame(&self, frame: i64) {
        let now = engine().platform.now();
        self.with_movie(|movie| movie.seek(movie.milliseconds(frame), now));
        self.last_frame.set(frame - 1);
    }

    fn set_rate(&self, rate: f64) -> Result<()> {
        if !(rate > 0.0 && rate.is_finite()) {
            return Err(Error::message("動画の再生速度が正しくありません"));
        }
        self.rate.set(rate);
        let now = engine().platform.now();
        self.with_movie(|movie| movie.set_rate(rate, now));
        Ok(())
    }

    /// 音声を使うかどうか。
    fn enable_audio(&self, is_enabled: bool) -> Result<()> {
        self.is_silent.set(!is_enabled);
        self.apply_volume();
        Ok(())
    }

    fn apply_volume(&self) {
        let gain = |level: i32| (level.clamp(0, 100) as f32 / 100.0).powf(1.661);
        let volume = if self.is_silent.get() {
            0
        } else {
            self.volume.get()
        };
        let (volume, balance) = (gain(volume / 1000), self.balance.get() / 1000);
        self.with_movie(|movie| {
            if let Some(voice) = &movie.voice {
                voice.set_gain(
                    volume * gain(100 - balance.max(0)),
                    volume * gain(100 + balance.min(0)),
                );
            }
        });
    }

    fn advance(&self, now: u64) {
        if self.status.get() != Status::Play {
            return;
        }
        if self.with_movie(|movie| movie.advance(now)) {
            let frame = self.with_movie(|movie| movie.frame());
            let last = self.last_frame.replace(frame);
            if self.mode.get() == LAYER_MODE {
                report(self.draw_layers(), "VideoOverlay");
                self.fire("onFrameUpdate", vec![frame.into()], true);
            } else {
                self.is_changed.set(true);
            }
            let period = self.period_frame.get();
            if period >= 0 && last < period && frame >= period {
                self.fire("onPeriod", vec![(Period::Frame as i64).into()], true);
            }
            if let Some((start, end)) = self.segment.get()
                && frame >= end
            {
                self.seek_frame(start);
                self.fire("onPeriod", vec![(Period::SegmentLoop as i64).into()], true);
            }
        }
        if self.with_movie(|movie| movie.is_ended) {
            if self.is_looping.get() && self.with_movie(|movie| movie.info.milliseconds) > 0 {
                self.seek_frame(0);
                self.fire("onPeriod", vec![(Period::Loop as i64).into()], true);
            } else {
                self.with_movie(Movie::pause);
                self.set_status(Status::Stop, true);
            }
        }
    }

    fn draw_layers(&self) -> Result<()> {
        let Some(image) = self.with_movie(|movie| movie.shown.clone()) else {
            return Ok(());
        };
        let layers = self.layers.borrow().clone();
        for layer in layers
            .iter()
            .filter_map(|layer| layer.as_object()?.native::<Layer>())
        {
            layer.show_image(&image)?;
        }
        Ok(())
    }
}

/// 対応していない動画の代わり。すぐに終わる。
struct Nothing;

impl VideoDecoder for Nothing {
    fn info(&self) -> VideoInfo {
        VideoInfo {
            width: 1,
            height: 1,
            ..VideoInfo::default()
        }
    }

    fn read(&mut self) -> Option<(u64, Bitmap)> {
        None
    }

    fn seek(&mut self, _: u64) {}

    fn take_audio(&mut self) -> Option<krkrz_audio::Track> {
        None
    }
}

fn this(call: &Call) -> Result<Rc<VideoOverlay>> {
    call.native()
}

/// 変わらない値。
macro_rules! constants {
    ($builder:expr, { $($name:literal => $value:expr;)* }) => {
        $builder$(.property($name, |_| Ok($value.into()), |_| Ok(Value::Void)))*
    };
}

/// 動画の色や重ね方を決める値。
macro_rules! mixer_values {
    ($builder:expr, { $($name:literal => $($field:ident).+: $kind:ty;)* }) => {
        $builder$(.property(
            $name,
            |call| Ok(this(call)?.mixer.borrow().$($field).+.into()),
            |call| {
                let video = this(call)?;
                video.mixer.borrow_mut().$($field).+ = call.get::<$kind>(0)?;
                video.is_changed.set(true);
                Ok(Value::Void)
            },
        ))*
    };
}

macro_rules! commands {
    ($builder:expr, { $($name:literal => $command:expr;)* }) => {
        $builder$(.method($name, |call| {
            let command: fn(&VideoOverlay, &Call) -> Result<()> = $command;
            command(&*this(call)?, call).map(|()| Value::Void)
        }))*
    };
}

macro_rules! properties {
    ($builder:expr, { $($name:literal => $get:expr, $set:expr;)* }) => {
        $builder$(.property(
            $name,
            |call| {
                let get: fn(&VideoOverlay) -> Value = $get;
                Ok(get(&*this(call)?))
            },
            |call| {
                let set: fn(&VideoOverlay, &Call) -> Result<()> = $set;
                set(&*this(call)?, call).map(|()| Value::Void)
            },
        ))*
    };
}

fn move_area(video: &VideoOverlay, change: impl FnOnce(&mut [i32; 4])) {
    let area = video.area.get();
    let mut values = [area.left, area.top, area.width(), area.height()];
    change(&mut values);
    video
        .area
        .set(Rect::new(values[0], values[1], values[2], values[3]));
    video.is_changed.set(true);
}

fn set_layer(video: &VideoOverlay, index: usize, layer: &Value) -> Result<()> {
    if layer
        .as_object()
        .is_some_and(|layer| layer.native::<Layer>().is_none())
    {
        return Err(Error::message("Layer クラスのオブジェクトを指定してください"));
    }
    video.layers.borrow_mut()[index] = layer.clone();
    Ok(())
}

pub fn register(global: &Object) {
    let builder = ClassBuilder::new("VideoOverlay", |object| object.attach(VideoOverlay::new()))
        .constructor(|call| {
            call.require(1)?;
            let video = this(call)?;
            video.object.replace(Some(call.this()?.downgrade()));
            video.action.construct(call.this()?, call.arg(0), None)?;
            Ok(Value::Void)
        })
        .method("onStatusChanged", |call| {
            this(call)?.action.invoke(
                call.this()?,
                "onStatusChanged",
                &[("status", call.arg(0).clone())],
            )
        })
        .method("onCallbackCommand", |call| {
            let args = [("command", call.arg(0).clone()), ("arg", call.arg(1).clone())];
            this(call)?
                .action
                .invoke(call.this()?, "onCallbackCommand", &args)
        })
        .method("onPeriod", |call| {
            this(call)?
                .action
                .invoke(call.this()?, "onPeriod", &[("reason", call.arg(0).clone())])
        })
        .method("onFrameUpdate", |call| {
            this(call)?
                .action
                .invoke(call.this()?, "onFrameUpdate", &[("frame", call.arg(0).clone())])
        })
        .getter("originalWidth", |call| {
            Ok(this(call)?.with_movie(|movie| movie.info.width).into())
        })
        .getter("originalHeight", |call| {
            Ok(this(call)?.with_movie(|movie| movie.info.height).into())
        })
        .getter("fps", |call| {
            Ok(this(call)?
                .with_movie(|movie| movie.info.frames_per_second)
                .into())
        })
        .getter("numberOfFrame", |call| {
            let frames = this(call)?
                .with_movie(|movie| movie.info.milliseconds as f64 * movie.info.frames_per_second / 1000.0);
            Ok((frames.round() as i64).into())
        })
        .getter("totalTime", |call| {
            Ok(this(call)?
                .with_movie(|movie| movie.info.milliseconds as i64)
                .into())
        })
        .getter("numberOfAudioStream", |call| {
            Ok(this(call)?
                .with_movie(|movie| i64::from(movie.voice.is_some()))
                .into())
        })
        .getter("numberOfVideoStream", |call| {
            Ok(this(call)?.with_movie(|_| 1).into())
        })
        .getter("segmentLoopStartFrame", |call| {
            Ok(this(call)?.segment.get().map_or(-1, |segment| segment.0).into())
        })
        .getter("segmentLoopEndFrame", |call| {
            Ok(this(call)?.segment.get().map_or(-1, |segment| segment.1).into())
        });
    let builder = commands!(builder, {
        "open" => |video, call| video.open(&call.get::<String>(0)?);
        "play" => |video, _| ok_after!(video.play());
        "stop" => |video, _| ok_after!(video.stop());
        "close" => |video, _| ok_after!(video.close());
        "pause" => |video, _| ok_after!(video.pause());
        "rewind" => |video, _| ok_after!(video.seek_frame(0));
        "prepare" => |video, _| ok_after!(video.prepare());
        "setPos" => |video, call| {
            let (left, top) = (call.get(0)?, call.get(1)?);
            Ok(move_area(video, |area| (area[0], area[1]) = (left, top)))
        };
        "setSize" => |video, call| {
            let (width, height) = (call.get(0)?, call.get(1)?);
            Ok(move_area(video, |area| (area[2], area[3]) = (width, height)))
        };
        "setBounds" => |video, call| {
            let values = [call.get(0)?, call.get(1)?, call.get(2)?, call.get(3)?];
            ok_after!(move_area(video, |area| *area = values))
        };
        "setSegmentLoop" => |video, call| ok_after!(video.segment.set(Some((call.get(0)?, call.get(1)?))));
        "cancelSegmentLoop" => |video, _| ok_after!(video.segment.set(None));
        "setPeriodEvent" => |video, call| ok_after!(video.period_frame.set(call.get(0)?));
        "cancelPeriodEvent" => |video, _| ok_after!(video.period_frame.set(-1));
        "selectAudioStream" => |video, call| video.enable_audio(call.get::<i64>(0)? == 0);
        "setMixingLayer" => |video, call| {
            let layer = super::layer::layer_of(call.arg(0))?;
            let (left, top) = layer.position();
            let (width, height) = layer.size();
            let image = layer.image().filter(|image| !image.bounds().is_empty());
            video.mixer.borrow_mut().overlay = image.map(|image| (image, Rect::new(left, top, width, height)));
            ok_after!(video.is_changed.set(true))
        };
        "resetMixingLayer" => |video, _| {
            video.mixer.borrow_mut().overlay = None;
            ok_after!(video.is_changed.set(true))
        };
    });
    let builder = constants!(builder, {
        "enabledVideoStream" => 0;
        "contrastRangeMin" => 0.0; "contrastRangeMax" => 2.0; "contrastDefaultValue" => 1.0; "contrastStepSize" => 0.01;
        "brightnessRangeMin" => -100.0; "brightnessRangeMax" => 100.0; "brightnessDefaultValue" => 0.0; "brightnessStepSize" => 1.0;
        "hueRangeMin" => -180.0; "hueRangeMax" => 180.0; "hueDefaultValue" => 0.0; "hueStepSize" => 1.0;
        "saturationRangeMin" => 0.0; "saturationRangeMax" => 2.0; "saturationDefaultValue" => 1.0; "saturationStepSize" => 0.01;
    });
    let builder = mixer_values!(builder, {
        "contrast" => colors.contrast: f64;
        "brightness" => colors.brightness: f64;
        "hue" => colors.hue: f64;
        "saturation" => colors.saturation: f64;
        "mixingMovieAlpha" => movie_opacity: f64;
        "mixingMovieBGColor" => background: u32;
    });
    properties!(builder, {
        "playRate" => |video| video.rate.get().into(), |video, call| video.set_rate(call.get(0)?);
        "enabledAudioStream" => |video| (if video.is_silent.get() { -1 } else { 0 }).into(), |video, call| {
            video.enable_audio(call.get::<i64>(0)? == 0)
        };
        "position" => |video| video.with_movie(|movie| movie.position as i64).into(), |video, call| {
            let (position, now) = (call.get::<i64>(0)?.max(0) as u64, engine().platform.now());
            ok_after!(video.with_movie(|movie| movie.seek(position, now)))
        };
        "frame" => |video| video.with_movie(|movie| movie.frame()).into(), |video, call| ok_after!(video.seek_frame(call.get(0)?));
        "left" => |video| video.area.get().left.into(), |video, call| {
            let value = call.get(0)?;
            ok_after!(move_area(video, |area| area[0] = value))
        };
        "top" => |video| video.area.get().top.into(), |video, call| {
            let value = call.get(0)?;
            ok_after!(move_area(video, |area| area[1] = value))
        };
        "width" => |video| video.area.get().width().into(), |video, call| {
            let value = call.get(0)?;
            ok_after!(move_area(video, |area| area[2] = value))
        };
        "height" => |video| video.area.get().height().into(), |video, call| {
            let value = call.get(0)?;
            ok_after!(move_area(video, |area| area[3] = value))
        };
        "visible" => |video| video.is_visible.get().into(), |video, call| {
            video.is_visible.set(call.get(0)?);
            ok_after!(video.is_changed.set(true))
        };
        "loop" => |video| video.is_looping.get().into(), |video, call| ok_after!(video.is_looping.set(call.get(0)?));
        "mode" => |video| video.mode.get().into(), |video, call| ok_after!(video.mode.set(call.get(0)?));
        "layer1" => |video| video.layers.borrow()[0].clone(), |video, call| set_layer(video, 0, call.arg(0));
        "layer2" => |video| video.layers.borrow()[1].clone(), |video, call| set_layer(video, 1, call.arg(0));
        "periodEventFrame" => |video| video.period_frame.get().into(), |video, call| ok_after!(video.period_frame.set(call.get(0)?));
        "audioVolume" => |video| video.volume.get().into(), |video, call| {
            video.volume.set(call.get::<i32>(0)?.clamp(0, MAX_VOLUME));
            ok_after!(video.apply_volume())
        };
        "audioBalance" => |video| video.balance.get().into(), |video, call| {
            video.balance.set(call.get::<i32>(0)?.clamp(-MAX_VOLUME, MAX_VOLUME));
            ok_after!(video.apply_volume())
        };
    })
    .register(global);
}
