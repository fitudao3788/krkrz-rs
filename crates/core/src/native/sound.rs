//! `WaveSoundBuffer` クラス。

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
};

use krkrz_audio::{Decoder, FLAG_COUNT, LoopInfo, Track, Voice};
use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value, call_value};

use super::vocoder;
use crate::{
    engine::engine,
    events::{self, Action},
};

const MAX_VOLUME: i32 = 100_000;
/// 操作の対象でない間は音を消す、`globalFocusMode` の値。
const MUTE_ON_DEACTIVATE: i64 = 2;
/// 音量を少しずつ変える間隔。ミリ秒。
const BEAT: i32 = 60;
/// 音量を音の大きさに直す指数。`3322 * log10(音量)` を 100 分の 1 デシベルとして扱うことによる。
const VOLUME_EXPONENT: f32 = 3322.0 / 2000.0;

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Unload,
    Stop,
    Play,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Unload => "unload",
            Self::Stop => "stop",
            Self::Play => "play",
        }
    }
}

#[derive(Clone, Copy)]
struct Fade {
    target: i32,
    step: i32,
    beats: i32,
    delay: i32,
}

pub struct Sound {
    action: Action,
    object: RefCell<Option<krkrz_tjs2::WeakObject>>,
    voice: RefCell<Option<Arc<Voice>>>,
    status: Cell<Status>,
    looping: Cell<bool>,
    paused: Cell<bool>,
    volume: Cell<i32>,
    volume2: Cell<i32>,
    pan: Cell<i32>,
    fade: Cell<Option<Fade>>,
    filters: Object,
    uses_history: Cell<bool>,
    /// 聞く人から見た音の位置。
    place: Cell<[f64; 3]>,
    flags: Flags,
}

/// スクリプトが読み書きする配列と、再生中のフラグをそろえる。
struct Flags {
    items: Object,
    known: Cell<[i64; FLAG_COUNT]>,
}

impl Flags {
    fn new() -> Self {
        let items = Object::array(vec![0.into(); FLAG_COUNT]);
        let weak = items.downgrade();
        let reset = Object::closure(move |_| {
            if let Some(items) = weak.upgrade().as_ref().and_then(Object::items) {
                items.borrow_mut().iter_mut().for_each(|item| *item = 0.into());
            }
            Ok(Value::Void)
        });
        items.define("reset", reset.into());
        Self {
            items,
            known: Cell::default(),
        }
    }

    fn synchronize(&self, voice: &Voice) {
        let Some(items) = self.items.items() else { return };
        let mut items = items.borrow_mut();
        items.resize(FLAG_COUNT, Value::Void);
        let mut known = self.known.get();
        for (index, (item, known)) in items.iter_mut().zip(&mut known).enumerate() {
            let written = item.int().unwrap_or(0);
            if written != *known {
                voice.set_flag(index, written as i32);
            }
            *known = i64::from(voice.flag(index));
            if written != *known {
                *item = (*known).into();
            }
        }
        self.known.set(known);
    }
}

pub struct Sounds {
    sounds: RefCell<Vec<Weak<Sound>>>,
    global_volume: Cell<i32>,
    global_focus_mode: Cell<i64>,
    is_inactive: Cell<bool>,
    next_beat: Cell<u64>,
    /// ファイルごとの音の大きさを答えるスクリプトの関数。Opus だけは別に決められる。
    gain_query: RefCell<Value>,
    opus_gain_query: RefCell<Value>,
}

impl Default for Sounds {
    fn default() -> Self {
        Self {
            sounds: RefCell::default(),
            global_volume: Cell::new(MAX_VOLUME),
            global_focus_mode: Cell::new(0),
            is_inactive: Cell::new(false),
            next_beat: Cell::new(0),
            gain_query: RefCell::default(),
            opus_gain_query: RefCell::default(),
        }
    }
}

impl Sounds {
    /// `name` の音の大きさ。デシベルで表す。
    fn gain_for(&self, name: &str, is_opus: bool) -> Option<f32> {
        let query = if is_opus {
            &self.opus_gain_query
        } else {
            &self.gain_query
        };
        let query = query.borrow().clone();
        query.as_object()?;
        let answer = call_value(&query, None, &[name.into()]);
        let decibels = answer.and_then(|answer| answer.real()).unwrap_or(0.0);
        Some(decibels as f32)
    }

    fn all(&self) -> Vec<Rc<Sound>> {
        self.sounds.borrow_mut().retain(|sound| sound.strong_count() > 0);
        self.sounds.borrow().iter().filter_map(Weak::upgrade).collect()
    }

    /// ゲームが操作の対象になっているかどうかが変わった。
    pub fn set_active(&self, is_active: bool) {
        self.is_inactive.set(!is_active);
        self.all().iter().for_each(|sound| sound.apply_volume());
    }

    fn is_muted(&self) -> bool {
        self.is_inactive.get() && self.global_focus_mode.get() >= MUTE_ON_DEACTIVATE
    }

    pub fn advance(&self, now: u64) {
        let is_beat = now >= self.next_beat.get();
        if is_beat {
            self.next_beat.set(now + BEAT as u64);
        }
        for sound in self.all() {
            sound.synchronize_flags();
            sound.fire_labels();
            if is_beat {
                sound.apply_filters();
                sound.advance_fade();
                sound.detect_end();
            }
        }
    }
}

impl Native for Sound {
    fn invalidate(&self) {
        if let Some(object) = self
            .object
            .borrow()
            .as_ref()
            .and_then(krkrz_tjs2::WeakObject::upgrade)
        {
            engine().events.cancel(&object);
        }
        self.object.replace(None);
        self.voice.replace(None);
        self.action.clear();
    }
}

impl Sound {
    fn new() -> Rc<Self> {
        let sound = Rc::new(Self {
            action: Action::default(),
            object: RefCell::default(),
            voice: RefCell::default(),
            status: Cell::new(Status::Unload),
            looping: Cell::new(false),
            paused: Cell::new(false),
            volume: Cell::new(MAX_VOLUME),
            volume2: Cell::new(MAX_VOLUME),
            pan: Cell::new(0),
            fade: Cell::new(None),
            filters: Object::array(Vec::new()),
            uses_history: Cell::new(false),
            place: Cell::default(),
            flags: Flags::new(),
        });
        engine().sounds.sounds.borrow_mut().push(Rc::downgrade(&sound));
        sound
    }

    pub fn voice(&self) -> Option<Arc<Voice>> {
        self.voice.borrow().clone()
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
        if self.status.replace(status) == status {
            return;
        }
        if !is_posted && let Some(owner) = self.owner() {
            engine().events.cancel(&owner);
        }
        self.fire("onStatusChanged", vec![status.name().into()], is_posted);
    }

    fn open(&self, name: &str) -> Result<()> {
        self.close();
        let engine = engine();
        let in_file = |error: String| Error::message(format!("{name} を再生できません: {error}"));
        let found = self
            .find(name)
            .ok_or_else(|| in_file("ファイルが見つかりません".into()))?;
        let mut decoder = Decoder::new(engine.storage.borrow_mut().open(&found)?).map_err(in_file)?;
        if let Some(decibels) = engine.sounds.gain_for(&found, decoder.is_opus()) {
            decoder.amplify(decibels);
        }
        let information = format!("{found}.sli");
        let has_information = engine.storage.borrow_mut().find(&information).is_some();
        let info = if has_information {
            let bytes = engine.storage.borrow_mut().read(&information)?;
            let info = LoopInfo::parse(&String::from_utf8_lossy(&bytes));
            info.ok_or_else(|| in_file("ループ情報を読めません".into()))?
        } else {
            LoopInfo::default()
        };
        let voice = engine.platform.mixer().add(Track::new(decoder, info));
        voice.set_looping(self.looping.get());
        voice.set_paused(self.paused.get());
        self.voice.replace(Some(voice));
        self.apply_volume();
        self.set_status(Status::Stop, false);
        Ok(())
    }

    fn find(&self, name: &str) -> Option<String> {
        let engine = engine();
        let mut storage = engine.storage.borrow_mut();
        [
            name.to_owned(),
            format!("{name}.wav"),
            format!("{name}.ogg"),
            format!("{name}.opus"),
        ]
        .into_iter()
        .find(|name| storage.find(name).is_some())
    }

    fn close(&self) {
        self.stop();
        self.voice.replace(None);
        self.set_status(Status::Unload, false);
    }

    fn apply_filters(&self) {
        if let Some(voice) = self.voice() {
            let change = vocoder::combine(&self.filters);
            voice.set_tempo(change.pitch, change.time);
        }
    }

    fn play(&self) {
        let Some(voice) = self.voice() else { return };
        self.apply_filters();
        if !voice.is_playing() {
            voice.play();
            self.set_status(Status::Play, false);
        }
    }

    fn stop(&self) {
        if let Some(voice) = self.voice() {
            voice.stop();
        }
        if self.status.get() != Status::Unload {
            self.set_status(Status::Stop, false);
        }
    }

    fn detect_end(&self) {
        if self.voice().is_some_and(|voice| voice.take_ended()) && self.status.get() == Status::Play {
            self.set_status(Status::Stop, true);
        }
    }

    fn synchronize_flags(&self) {
        self.voice().inspect(|voice| self.flags.synchronize(voice));
    }

    /// 音の位置による、左右それぞれの大きさ。離れるほど小さくなる。
    fn place_gain(&self) -> (f32, f32) {
        let [x, y, z] = self.place.get();
        let distance = (x * x + y * y + z * z).sqrt();
        if distance == 0.0 {
            return (1.0, 1.0);
        }
        let (near, side) = (1.0 / distance.max(1.0), x / distance);
        (
            (near * (1.0 - side.max(0.0))) as f32,
            (near * (1.0 + side.min(0.0))) as f32,
        )
    }

    fn move_to(&self, change: impl FnOnce(&mut [f64; 3])) -> Result<()> {
        let mut place = self.place.get();
        change(&mut place);
        self.place.set(place);
        self.apply_volume();
        Ok(())
    }

    fn fire_labels(&self) {
        let labels = self
            .voice()
            .map(|voice| voice.take_passed_labels())
            .unwrap_or_default();
        for label in labels {
            self.fire("onLabel", vec![label.name.into()], true);
        }
    }

    fn set_volume(&self, volume: i32) {
        self.volume.set(volume.clamp(0, MAX_VOLUME));
        self.apply_volume();
    }

    fn apply_volume(&self) {
        let Some(voice) = self.voice() else { return };
        let combine = |volume: i32, other: i32| (volume / 10) * (other / 10) / 1000;
        let volume = combine(
            combine(self.volume.get(), self.volume2.get()),
            engine().sounds.global_volume.get(),
        );
        // 100 段階に丸めてから、音の大きさに直す。
        let gain = |level: i32| (level.clamp(0, 100) as f32 / 100.0).powf(VOLUME_EXPONENT);
        let pan = self.pan.get() / 1000;
        let volume = gain(volume / 1000);
        let volume = if engine().sounds.is_muted() { 0.0 } else { volume };
        let (left, right) = self.place_gain();
        voice.set_gain(
            left * volume * gain(100 - pan.max(0)),
            right * volume * gain(100 + pan.min(0)),
        );
    }

    fn start_fade(&self, target: i32, time: i32, delay: i32) -> Result<()> {
        if time <= 0 || delay < 0 {
            return Err(Error::message("fade の時間が正しくありません"));
        }
        self.fade.set(None);
        let step = (i64::from(target - self.volume.get()) * i64::from(BEAT) / i64::from(time)) as i32;
        let fade = Fade {
            target,
            step,
            beats: time / BEAT,
            delay,
        };
        self.fade.set(Some(fade));
        if fade.beats == 0 && delay == 0 {
            self.stop_fade(false);
        }
        Ok(())
    }

    fn advance_fade(&self) {
        let Some(mut fade) = self.fade.get() else { return };
        if fade.delay > 0 {
            fade.delay = (fade.delay - BEAT).max(0);
        } else if fade.beats <= 1 {
            self.stop_fade(true);
            return;
        } else {
            fade.beats -= 1;
            self.set_volume(self.volume.get() + fade.step);
        }
        self.fade.set(Some(fade));
    }

    fn stop_fade(&self, is_posted: bool) {
        if let Some(fade) = self.fade.take() {
            self.set_volume(fade.target);
            self.fire("onFadeCompleted", Vec::new(), is_posted);
        }
    }

    fn labels(&self) -> Object {
        let labels = Object::dictionary();
        let Some(voice) = self.voice() else { return labels };
        for label in voice.labels().into_iter().filter(|label| !label.name.is_empty()) {
            let item = Object::dictionary();
            item.define("name", label.name.as_str().into());
            item.define("samplePosition", (label.position as i64).into());
            item.define(
                "position",
                ((label.position * 1000 / u64::from(voice.rate())) as i64).into(),
            );
            labels.define(&label.name, item.into());
        }
        labels
    }
}

fn this(call: &Call) -> Result<Rc<Sound>> {
    call.native()
}

macro_rules! commands {
    ($builder:expr, { $($name:literal => $command:expr;)* }) => {
        $builder$(.method($name, |call| {
            let command: fn(&Rc<Sound>, &Call) -> Result<()> = $command;
            command(&this(call)?, call).map(|()| Value::Void)
        }))*
    };
}

macro_rules! properties {
    ($builder:expr, { $($name:literal => $get:expr, $set:expr;)* }) => {
        $builder$(.property(
            $name,
            |call| {
                let get: fn(&Rc<Sound>) -> Value = $get;
                Ok(get(&this(call)?))
            },
            |call| {
                let set: fn(&Rc<Sound>, &Call) -> Result<()> = $set;
                set(&this(call)?, call).map(|()| Value::Void)
            },
        ))*
    };
}

fn in_voice<T: Into<Value>>(sound: &Sound, get: impl FnOnce(&Voice) -> T) -> Value {
    sound.voice().map_or(0.into(), |voice| get(&voice).into())
}

fn milliseconds(voice: &Voice, frames: u64) -> i64 {
    (frames * 1000 / u64::from(voice.rate())) as i64
}

pub fn register(global: &Object) {
    let builder = ClassBuilder::new("WaveSoundBuffer", |object| object.attach(Sound::new()))
        .constant("PhaseVocoder", vocoder::class())
        .constructor(|call| {
            call.require(1)?;
            let sound = this(call)?;
            sound.object.replace(Some(call.this()?.downgrade()));
            sound.action.construct(call.this()?, call.arg(0), None)?;
            Ok(Value::Void)
        })
        .static_method("freeDirectSound", |_| Ok(Value::Void))
        // `wuvorbis.dll` と `wuopus.dll` の、ファイルごとの音の大きさをデシベルで尋ねる関数。
        .static_method("setGainQueryCallback", |call| {
            engine().sounds.gain_query.replace(call.arg(0).clone());
            Ok(Value::Void)
        })
        .static_method("setGainQueryCallbackOPUS", |call| {
            engine().sounds.opus_gain_query.replace(call.arg(0).clone());
            Ok(Value::Void)
        })
        .static_property(
            "globalVolume",
            |_| Ok(engine().sounds.global_volume.get().into()),
            Some(|call| {
                let engine = engine();
                engine
                    .sounds
                    .global_volume
                    .set(call.get::<i32>(0)?.clamp(0, MAX_VOLUME));
                engine.sounds.all().iter().for_each(|sound| sound.apply_volume());
                Ok(Value::Void)
            }),
        )
        .static_property(
            "globalFocusMode",
            |_| Ok(engine().sounds.global_focus_mode.get().into()),
            Some(|call| {
                let engine = engine();
                engine.sounds.global_focus_mode.set(call.get(0)?);
                engine.sounds.all().iter().for_each(|sound| sound.apply_volume());
                Ok(Value::Void)
            }),
        )
        .method("onStatusChanged", |call| {
            this(call)?.action.invoke(
                call.this()?,
                "onStatusChanged",
                &[("status", call.arg(0).clone())],
            )
        })
        .method("onFadeCompleted", |call| {
            this(call)?.action.invoke(call.this()?, "onFadeCompleted", &[])
        })
        .method("onLabel", |call| {
            this(call)?
                .action
                .invoke(call.this()?, "onLabel", &[("name", call.arg(0).clone())])
        })
        .getter("status", |call| Ok(this(call)?.status.get().name().into()))
        .getter("labels", |call| Ok(this(call)?.labels().into()))
        .getter("filters", |call| Ok(this(call)?.filters.clone().into()))
        .getter("flags", |call| {
            let sound = this(call)?;
            sound.synchronize_flags();
            Ok(sound.flags.items.clone().into())
        })
        // 波形を DLL に渡すためのもの。ここでは使い道がない。
        .method("getVisBuffer", |_| Ok(0.into()))
        .getter("totalTime", |call| {
            Ok(in_voice(&*this(call)?, |voice| {
                milliseconds(voice, voice.total())
            }))
        })
        .getter("bits", |call| Ok(in_voice(&*this(call)?, |_| 16)))
        .getter("channels", |call| {
            Ok(in_voice(&*this(call)?, |voice| voice.channels() as i64))
        });
    let builder = commands!(builder, {
        "open" => |sound, call| sound.open(&call.get::<String>(0)?);
        "play" => |sound, _| ok_after!(sound.play());
        "stop" => |sound, _| ok_after!(sound.stop());
        "fade" => |sound, call| sound.start_fade(call.get(0)?, call.get(1)?, call.get_or(2, 0)?);
        "stopFade" => |sound, _| ok_after!(sound.stop_fade(false));
        "setPos" => |sound, call| {
            let place = [call.get(0)?, call.get(1)?, call.get(2)?];
            sound.move_to(|current| *current = place)
        };
    });
    properties!(builder, {
        "position" => |sound| in_voice(sound, |voice| milliseconds(voice, voice.position())), |sound, call| {
            let time = call.get::<i64>(0)?.max(0) as u64;
            sound.voice().inspect(|voice| voice.seek(time * u64::from(voice.rate()) / 1000));
            Ok(())
        };
        "samplePosition" => |sound| in_voice(sound, |voice| voice.position() as i64), |sound, call| {
            let position = call.get::<i64>(0)?.max(0) as u64;
            sound.voice().inspect(|voice| voice.seek(position));
            Ok(())
        };
        "paused" => |sound| sound.paused.get().into(), |sound, call| {
            sound.paused.set(call.get(0)?);
            sound.voice().inspect(|voice| voice.set_paused(sound.paused.get()));
            Ok(())
        };
        "looping" => |sound| sound.looping.get().into(), |sound, call| {
            sound.looping.set(call.get(0)?);
            sound.voice().inspect(|voice| voice.set_looping(sound.looping.get()));
            Ok(())
        };
        "volume" => |sound| sound.volume.get().into(), |sound, call| ok_after!(sound.set_volume(call.get(0)?));
        "volume2" => |sound| sound.volume2.get().into(), |sound, call| {
            sound.volume2.set(call.get::<i32>(0)?.clamp(0, MAX_VOLUME));
            ok_after!(sound.apply_volume())
        };
        "pan" => |sound| sound.pan.get().into(), |sound, call| {
            sound.pan.set(call.get::<i32>(0)?.clamp(-MAX_VOLUME, MAX_VOLUME));
            ok_after!(sound.apply_volume())
        };
        "frequency" => |sound| in_voice(sound, |voice| i64::from(voice.frequency())), |sound, call| {
            let frequency = call.get::<i32>(0)?.max(1) as u32;
            sound.voice().inspect(|voice| voice.set_frequency(frequency));
            Ok(())
        };
        "useVisBuffer" => |sound| sound.uses_history.get().into(), |sound, call| ok_after!(sound.uses_history.set(call.get(0)?));
        "posX" => |sound| sound.place.get()[0].into(), |sound, call| {
            let value = call.get(0)?;
            sound.move_to(|place| place[0] = value)
        };
        "posY" => |sound| sound.place.get()[1].into(), |sound, call| {
            let value = call.get(0)?;
            sound.move_to(|place| place[1] = value)
        };
        "posZ" => |sound| sound.place.get()[2].into(), |sound, call| {
            let value = call.get(0)?;
            sound.move_to(|place| place[2] = value)
        };
    })
    .register(global);
}

/// `getSample.dll`。直近に鳴った音の大きさを読めるようにする。
pub fn register_samples(global: &Object) {
    ClassBuilder::extend(global, "WaveSoundBuffer")
        .getter("sampleValue", |call| {
            const COUNT: usize = 100;
            let voice = this(call)?.voice.borrow().clone();
            let peak = voice.map_or(0.0, |voice| {
                voice
                    .recent(COUNT)
                    .as_flattened()
                    .iter()
                    .fold(0f32, |peak, value| peak.max(value * value))
            });
            Ok(f64::from(peak).into())
        })
        .static_method("setDefaultCounts", |_| Ok(Value::Void))
        .static_method("setDefaultAheads", |_| Ok(Value::Void));
}
