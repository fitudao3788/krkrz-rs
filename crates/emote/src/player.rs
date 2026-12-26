//! `EmotePlayer`。1 体のキャラクターの動きを進めて描く。

use std::{cell::RefCell, rc::Rc};

use eluna::{EmotePlayerControl, EmoteRuntime, TimelinePlayMode};
use krkrz_core::{
    engine,
    extension::{Layer, layer_of},
};
use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value};

use crate::{
    ResourceManager,
    model::Model,
    render::{self, Pose},
    worker::Worker,
};

const TICKS_PER_MILLISECOND: f64 = 60.0 / 1000.0;
/// 色を変えないことを表す `0xAARRGGBB`。
const NEUTRAL_COLOR: u32 = 0xff80_8080;

/// 時間をかけて変わる色。
struct Color {
    start: [f32; 4],
    goal: [f32; 4],
    elapsed: f32,
    duration: f32,
    easing: f32,
}

impl Color {
    fn new(color: u32) -> Self {
        let goal = channels(color);
        Self {
            start: goal,
            goal,
            elapsed: 0.0,
            duration: 0.0,
            easing: 0.0,
        }
    }

    fn is_changing(&self) -> bool {
        self.elapsed < self.duration
    }

    fn current(&self) -> [f32; 4] {
        if !self.is_changing() {
            return self.goal;
        }
        let ratio = eluna_ease(self.elapsed / self.duration, self.easing);
        std::array::from_fn(|index| self.start[index] + (self.goal[index] - self.start[index]) * ratio)
    }

    fn change(&mut self, color: u32, duration: f32, easing: f32) {
        *self = Self {
            start: self.current(),
            goal: channels(color),
            elapsed: 0.0,
            duration,
            easing,
        };
    }
}

/// `easing` が正なら終わりに向けて速く、負なら遅くなる。
fn eluna_ease(ratio: f32, easing: f32) -> f32 {
    if easing >= 0.0 {
        ratio.powf(1.0 + easing)
    } else {
        1.0 - (1.0 - ratio).powf(1.0 - easing)
    }
}

/// 赤、緑、青、不透明度に掛ける値。`0x80` の色で元のままになる。
fn channels(color: u32) -> [f32; 4] {
    let channel = |shift: u32| (color >> shift & 0xff) as f32;
    [
        channel(16) / 128.0,
        channel(8) / 128.0,
        channel(0) / 128.0,
        channel(24) / 255.0,
    ]
}

struct State {
    model: Rc<Model>,
    worker: Worker,
}

pub struct EmotePlayer {
    manager: RefCell<Option<Rc<ResourceManager>>>,
    chara: RefCell<String>,
    state: RefCell<Option<State>>,
    color: RefCell<Color>,
    pose: RefCell<Pose>,
}

impl Native for EmotePlayer {}

/// 複製したモデルに引き継ぐ状態。
struct Snapshot(EmoteRuntime);

impl Native for Snapshot {}

impl EmotePlayer {
    fn new() -> Self {
        Self {
            manager: RefCell::default(),
            chara: RefCell::default(),
            state: RefCell::default(),
            color: RefCell::new(Color::new(NEUTRAL_COLOR)),
            pose: RefCell::default(),
        }
    }

    fn play(&self, motion: &str) -> Result<()> {
        let manager = self
            .manager
            .borrow()
            .clone()
            .ok_or_else(|| Error::message("モデルが読み込まれていません"))?;
        let model = manager.joined()?;
        let chara = self.chara.borrow();
        if model.initial.schema().base_object != *chara {
            return Err(Error::message(format!("読み込まれていないモデルです: {chara}")));
        }
        let mut runtime = model.initial.clone();
        if runtime.active_motion() != Some(motion) {
            runtime
                .start_motion(motion)
                .map_err(|error| Error::message(error.to_string()))?;
        }
        self.state.replace(Some(State {
            model,
            worker: Worker::new(runtime),
        }));
        Ok(())
    }

    /// 変数や時間軸を、`metadata` の持ち主のものにする。
    fn use_metadata(&self, metadata: &Object) -> Result<()> {
        let owner = self
            .manager
            .borrow()
            .as_ref()
            .and_then(|manager| manager.find_by_metadata(metadata));
        if let (Some(state), Some(owner)) = (&mut *self.state.borrow_mut(), owner)
            && !Rc::ptr_eq(&state.model, &owner)
        {
            let runtime = state
                .worker
                .read(|runtime| runtime.with_metadata_of(&owner.initial))?;
            state.worker = Worker::new(runtime.map_err(|error| Error::message(error.to_string()))?);
        }
        Ok(())
    }

    fn progress(&self, milliseconds: f64) {
        let ticks = (milliseconds.max(0.0) * TICKS_PER_MILLISECOND) as f32;
        self.color.borrow_mut().elapsed += ticks;
        if let Some(state) = &*self.state.borrow() {
            state.worker.progress(ticks);
        }
    }

    fn draw(&self, layer: &Layer) -> Result<()> {
        let state = self.state.borrow();
        let Some(state) = &*state else { return Ok(()) };
        state.worker.draw(|runtime| {
            let (pose, color) = (self.pose.borrow(), self.color.borrow().current());
            layer.edit_image(|image, clip| render::draw(image, clip, runtime, &state.model, &pose, color))
        })
    }

    fn is_animating(&self) -> Result<bool> {
        if self.color.borrow().is_changing() {
            return Ok(true);
        }
        let state = self.state.borrow();
        state.as_ref().map_or(Ok(false), |state| {
            state.worker.read(|runtime| runtime.inner_player().is_animating())
        })
    }
}

/// 再生中のものから値を読む。まだ何も再生していなければ void。
fn read(call: &Call, operation: impl FnOnce(&EmoteRuntime) -> Value) -> Result<Value> {
    let player: Rc<EmotePlayer> = call.native()?;
    let state = player.state.borrow();
    state
        .as_ref()
        .map_or(Ok(Value::Void), |state| state.worker.read(operation))
}

/// 再生中のものの値を変える。形は次に描くときに計算する。
fn change(call: &Call, operation: impl FnOnce(&mut eluna::ElunaPlayer)) -> Result<Value> {
    let player: Rc<EmotePlayer> = call.native()?;
    if let Some(state) = &*player.state.borrow() {
        state
            .worker
            .change(|runtime| operation(runtime.inner_player_mut()))?;
    }
    Ok(Value::Void)
}

/// 途中の動きを見せずに、変えた後の形にする。
fn jump(call: &Call, operation: impl FnOnce(&mut eluna::ElunaPlayer)) -> Result<Value> {
    let player: Rc<EmotePlayer> = call.native()?;
    if let Some(state) = &*player.state.borrow() {
        state.worker.hurry();
    }
    change(call, operation)
}

fn labels<'a>(labels: impl IntoIterator<Item = &'a str>) -> Value {
    Object::array(labels.into_iter().map(Value::from).collect()).into()
}

fn real(value: f32) -> Value {
    f64::from(value).into()
}

fn playing_timelines(runtime: &EmoteRuntime) -> Value {
    let describe = |(label, flags): (String, u32)| {
        let item = Object::dictionary();
        item.define("label", label.as_str().into());
        item.define("flags", i64::from(flags).into());
        item.define("blendRatio", real(runtime.timeline_blend_ratio(&label)));
        item.into()
    };
    Object::array(
        runtime
            .playing_timeline_info()
            .into_iter()
            .map(describe)
            .collect(),
    )
    .into()
}

fn variable_frames(call: &Call) -> Result<Value> {
    let name = call.get::<String>(0)?;
    read(call, |runtime| {
        let Some(variable) = runtime.inner_player().variables().get(&name) else {
            return Object::array(Vec::new()).into();
        };
        let describe = |frame: &eluna::EmoteVariableFrameInfo| {
            let item = Object::dictionary();
            item.define("label", frame.label.as_str().into());
            item.define("frame", real(frame.value));
            item.into()
        };
        Object::array(variable.info.frames.iter().map(describe).collect()).into()
    })
}

fn set_timeline_blend_ratio(call: &Call) -> Result<Value> {
    call.require(2)?;
    let (name, ratio): (String, f64) = (call.get(0)?, call.get(1)?);
    let (ticks, easing) = (call.get_or(2, 0.0)?, call.get_or(3, 0.0)?);
    change(call, |player| {
        player.set_timeline_blend_ratio(&name, ratio as f32, ticks as f32, easing as f32, false)
    })
}

fn set_variable(call: &Call) -> Result<Value> {
    call.require(2)?;
    let (name, value): (String, f64) = (call.get(0)?, call.get(1)?);
    let (ticks, easing) = (call.get_or(2, 0.0)?, call.get_or(3, 0.0)?);
    change(call, |player| {
        player.set_variable_timed(&name, value as f32, ticks as f32, easing as f32)
    })
}

fn play_timeline(call: &Call) -> Result<Value> {
    let name = call.get::<String>(0)?;
    let mode = TimelinePlayMode {
        flags: call.get_or::<i64>(1, 0)? as u32,
        looping: false,
    };
    change(call, |player| player.play_timeline(&name, mode))
}

fn draw(call: &Call) -> Result<Value> {
    let player: Rc<EmotePlayer> = call.native()?;
    let target = call.arg(0).object()?;
    let layer = match target.native::<Layer>() {
        Some(layer) => layer,
        // `SeparateLayerAdaptor` と `D3DAdaptor` は、描く先のレイヤーを用意して返す。
        None => layer_of(&target.call_member(&"prepare".into(), &[], target)?)?,
    };
    player.draw(&layer)?;
    Ok(Value::Void)
}

pub fn class() -> Object {
    ClassBuilder::new("EmotePlayer", |object| object.attach(Rc::new(EmotePlayer::new())))
        .constructor(|call| {
            let player: Rc<EmotePlayer> = call.native()?;
            player.manager.replace(
                call.arg(0)
                    .as_object()
                    .and_then(Object::native::<ResourceManager>),
            );
            Ok(Value::Void)
        })
        .property(
            "chara",
            |call| Ok(call.native::<EmotePlayer>()?.chara.borrow().as_str().into()),
            |call| {
                call.native::<EmotePlayer>()?.chara.replace(call.get(0)?);
                Ok(Value::Void)
            },
        )
        .getter("motion", |call| {
            read(call, |runtime| runtime.active_motion().unwrap_or_default().into())
        })
        .method("play", |call| {
            call.native::<EmotePlayer>()?.play(&call.get::<String>(0)?)?;
            Ok(Value::Void)
        })
        .method("initPhysics", |call| {
            if let Some(metadata) = call.arg(0).as_object() {
                call.native::<EmotePlayer>()?.use_metadata(metadata)?;
            }
            Ok(Value::Void)
        })
        .method("progress", |call| {
            call.native::<EmotePlayer>()?.progress(call.get(0)?);
            Ok(Value::Void)
        })
        .method("skip", |call| {
            let player: Rc<EmotePlayer> = call.native()?;
            let mut color = player.color.borrow_mut();
            color.elapsed = color.duration;
            jump(call, |player| player.skip())
        })
        .method("pass", |call| jump(call, |player| player.pass()))
        .method("draw", draw)
        .getter("animating", |call| {
            Ok(call.native::<EmotePlayer>()?.is_animating()?.into())
        })
        .getter("playing", |call| {
            Ok(call.native::<EmotePlayer>()?.is_animating()?.into())
        })
        .method("serialize", |call| {
            read(call, |runtime| {
                let snapshot = Object::plain();
                snapshot.attach(Rc::new(Snapshot(runtime.clone())));
                snapshot.into()
            })
        })
        .method("unserialize", |call| {
            let player: Rc<EmotePlayer> = call.native()?;
            if let (Some(state), Some(snapshot)) = (
                &mut *player.state.borrow_mut(),
                call.arg(0).as_object().and_then(Object::native::<Snapshot>),
            ) {
                state.worker = Worker::new(snapshot.0.clone());
            }
            Ok(Value::Void)
        })
        .method("getMainTimelineLabelList", |call| {
            read(call, |runtime| labels(runtime.main_timeline_labels()))
        })
        .method("getDiffTimelineLabelList", |call| {
            read(call, |runtime| labels(runtime.diff_timeline_labels()))
        })
        .method("getPlayingTimelineInfoList", |call| read(call, playing_timelines))
        .method("getLoopTimeline", |call| {
            let name = call.get::<String>(0)?;
            read(call, |runtime| runtime.is_loop_timeline(&name).into())
        })
        .method("getTimelinePlaying", |call| {
            let name = call.get::<String>(0)?;
            read(call, |runtime| runtime.is_timeline_playing(&name).into())
        })
        .method("getTimelineBlendRatio", |call| {
            let name = call.get::<String>(0)?;
            read(call, |runtime| real(runtime.timeline_blend_ratio(&name)))
        })
        .method("playTimeline", play_timeline)
        .method("stopTimeline", |call| {
            let name = call.get::<String>(0)?;
            change(call, |player| player.stop_timeline(&name))
        })
        .method("setTimelineBlendRatio", set_timeline_blend_ratio)
        .method("fadeOutTimeline", |call| {
            let (name, ticks, easing): (String, f64, f64) =
                (call.get(0)?, call.get_or(1, 0.0)?, call.get_or(2, 0.0)?);
            change(call, |player| {
                player.fade_out_timeline(&name, ticks as f32, easing as f32)
            })
        })
        .method("setVariable", set_variable)
        .method("getVariable", |call| {
            let name = call.get::<String>(0)?;
            read(call, |runtime| {
                real(runtime.inner_player().variable_value(&name).unwrap_or(0.0))
            })
        })
        .getter("variableKeys", |call| {
            read(call, |runtime| {
                labels(runtime.inner_player().variables().keys().map(String::as_str))
            })
        })
        .method("getVariableFrameList", variable_frames)
        .method("setColor", |call| {
            let (color, ticks, easing) = (
                call.get::<i64>(0)? as u32,
                call.get_or(1, 0.0)?,
                call.get_or(2, 0.0)?,
            );
            call.native::<EmotePlayer>()?
                .color
                .borrow_mut()
                .change(color, ticks as f32, easing as f32);
            Ok(Value::Void)
        })
        .method("setCoord", |call| {
            let (x, y): (f64, f64) = (call.get(0)?, call.get(1)?);
            call.native::<EmotePlayer>()?.pose.borrow_mut().coordinate = [x, y];
            change(call, |player| player.set_coord(x as f32, y as f32))
        })
        .method("setRotate", |call| {
            let angle: f64 = call.get(0)?;
            call.native::<EmotePlayer>()?.pose.borrow_mut().angle = angle;
            change(call, |player| player.set_rot(angle as f32))
        })
        .method("setScale", |call| {
            let scale: f64 = call.get(0)?;
            call.native::<EmotePlayer>()?.pose.borrow_mut().scale = scale;
            change(call, |player| player.set_scale(scale as f32))
        })
        .method("setDrawAffineTranslateMatrix", |call| {
            call.require(6)?;
            let matrix = [
                call.get(0)?,
                call.get(1)?,
                call.get(2)?,
                call.get(3)?,
                call.get(4)?,
                call.get(5)?,
            ];
            call.native::<EmotePlayer>()?.pose.borrow_mut().set_affine(matrix);
            Ok(Value::Void)
        })
        .property(
            "meshDivisionRatio",
            |call| Ok(call.native::<EmotePlayer>()?.pose.borrow().division_ratio.into()),
            |call| {
                call.native::<EmotePlayer>()?.pose.borrow_mut().division_ratio = call.get(0)?;
                Ok(Value::Void)
            },
        )
        .property(
            "bustScale",
            |call| read(call, |runtime| real(runtime.inner_player().bust_scale())),
            |call| {
                let scale: f64 = call.get(0)?;
                change(call, |player| player.set_bust_scale(scale as f32))
            },
        )
        .property(
            "hairScale",
            |call| read(call, |runtime| real(runtime.inner_player().hair_scale())),
            |call| {
                let scale: f64 = call.get(0)?;
                change(call, |player| player.set_hair_scale(scale as f32))
            },
        )
        .property(
            "partsScale",
            |call| read(call, |runtime| real(runtime.inner_player().parts_scale())),
            |call| {
                let scale: f64 = call.get(0)?;
                change(call, |player| player.set_parts_scale(scale as f32))
            },
        )
        .method("startWind", |call| {
            call.require(5)?;
            let value = |index| call.get::<f64>(index).map(|value| value as f32);
            let (start, goal, speed, weakest, strongest) =
                (value(0)?, value(1)?, value(2)?, value(3)?, value(4)?);
            change(call, |player| {
                player.start_wind(start, goal, speed, weakest, strongest)
            })
        })
        .method("stopWind", |call| change(call, |player| player.stop_wind()))
        .build()
}

/// `Player` は、使われていない形式 (`.mtn`) のためのもの。
pub fn motion_class() -> Object {
    ClassBuilder::new("Player", |_| {})
        .constructor(|_| {
            engine().log("未対応の形式のモーション");
            Ok(Value::Void)
        })
        .build()
}
