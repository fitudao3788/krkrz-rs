//! 音の高さと長さを変えるフィルター。`WaveSoundBuffer.filters` に入れて使う。

use std::{cell::Cell, rc::Rc};

use krkrz_tjs2::{Call, ClassBuilder, Native, Object, Result, Value};

pub struct PhaseVocoder {
    window: Cell<i64>,
    overlap: Cell<i64>,
    pitch: Cell<f64>,
    time: Cell<f64>,
}

impl Default for PhaseVocoder {
    fn default() -> Self {
        Self {
            window: Cell::new(4096),
            overlap: Cell::new(0),
            pitch: Cell::new(1.0),
            time: Cell::new(1.0),
        }
    }
}

impl Native for PhaseVocoder {}

/// 音の高さと長さの倍率。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Change {
    pub pitch: f64,
    pub time: f64,
}

/// `filters` の中のすべてのフィルターを合わせた変化。
pub fn combine(filters: &Object) -> Change {
    let items = filters
        .items()
        .map(|items| items.borrow().clone())
        .unwrap_or_default();
    let vocoders = items
        .iter()
        .filter_map(|item| item.as_object()?.native::<PhaseVocoder>());
    vocoders.fold(
        Change {
            pitch: 1.0,
            time: 1.0,
        },
        |change, vocoder| Change {
            pitch: change.pitch * vocoder.pitch.get(),
            time: change.time * vocoder.time.get(),
        },
    )
}

fn this(call: &Call) -> Result<Rc<PhaseVocoder>> {
    call.native()
}

pub fn class() -> Object {
    macro_rules! member {
        ($name:ident) => {
            (
                |call: &Call| Ok(this(call)?.$name.get().into()),
                |call: &Call| {
                    this(call)?.$name.set(call.get(0)?);
                    Ok(Value::Void)
                },
            )
        };
    }
    let (window, overlap, pitch, time) = (member!(window), member!(overlap), member!(pitch), member!(time));
    ClassBuilder::new("PhaseVocoder", |object| {
        object.attach(Rc::<PhaseVocoder>::default())
    })
    .constructor(|_| Ok(Value::Void))
    .property("window", window.0, window.1)
    .property("overlap", overlap.0, overlap.1)
    .property("pitch", pitch.0, pitch.1)
    .property("time", time.0, time.1)
    .getter("interface", |_| Ok(0.into()))
    .build()
}
