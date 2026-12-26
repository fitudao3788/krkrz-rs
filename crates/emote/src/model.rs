//! E-mote のモデル。骨組みと画像を 1 つのファイルに持つ。

use std::{
    cell::{OnceCell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

use eluna::{EmoteLoadOptions, EmoteRuntime, EmoteTextureSource, PsbValue};
use krkrz_core::{engine, extension::decompress};
use krkrz_graphics::Bitmap;
use krkrz_tjs2::{Error, Object, Result, Value};
use rayon::prelude::*;

pub struct Model {
    /// 動き始める前の状態。再生するたびに複製する。
    pub initial: EmoteRuntime,
    /// 結合したモデルの元と、その画像の番号の始まり。
    parts: Vec<(u32, Rc<Model>)>,
    textures: HashMap<u32, Bitmap>,
    description: OnceCell<Value>,
}

thread_local! {
    static KEYS: RefCell<Vec<u32>> = RefCell::default();
    static OPENED: RefCell<HashMap<String, Weak<Model>>> = RefCell::default();
}

/// モデルを開く鍵の候補を決める。
pub fn set_keys(keys: Vec<u32>) {
    KEYS.set(keys);
}

impl Model {
    pub fn open(name: &str) -> Result<Rc<Self>> {
        Self::shared(name, || Self::load(name))
    }

    /// 互いの部品を参照するモデルを、1 つにまとめる。
    pub fn join(models: &[(String, Rc<Self>)]) -> Result<Rc<Self>> {
        if let [(_, model)] = models {
            return Ok(model.clone());
        }
        let names: Vec<_> = models.iter().map(|(name, _)| name.as_str()).collect();
        Self::shared(&names.join("\n"), || {
            let runtimes: Vec<_> = models.iter().map(|(_, model)| &model.initial).collect();
            let initial = EmoteRuntime::join(&runtimes).map_err(|error| Error::message(error.to_string()))?;
            let starts = models.iter().scan(0, |next, (_, model)| {
                let start = *next;
                *next += model.initial.resource_count();
                Some((start, model.clone()))
            });
            Ok(Self {
                parts: starts.collect(),
                ..Self::new(initial)
            })
        })
    }

    fn new(initial: EmoteRuntime) -> Self {
        Self {
            initial,
            parts: Vec::new(),
            textures: HashMap::new(),
            description: OnceCell::new(),
        }
    }

    /// 使われているモデルなら、作り直さずに共有する。
    fn shared(name: &str, create: impl FnOnce() -> Result<Self>) -> Result<Rc<Self>> {
        if let Some(model) = OPENED.with_borrow(|opened| opened.get(name)?.upgrade()) {
            return Ok(model);
        }
        let model = Rc::new(create()?);
        OPENED.with_borrow_mut(|opened| {
            opened.retain(|_, model| model.strong_count() > 0);
            opened.insert(name.into(), Rc::downgrade(&model));
        });
        Ok(model)
    }

    fn load(name: &str) -> Result<Self> {
        let bytes = decompress(engine().storage.borrow_mut().read(name)?)?;
        let keys = KEYS.with_borrow(Clone::clone);
        // 時間軸を再生するのはスクリプト。勝手に再生すると、見本の動きの途中の値が、口や目の基準として残る。
        let plain = EmoteLoadOptions {
            autoplay_timeline: false,
            ..EmoteLoadOptions::default()
        };
        let keys = keys.iter().map(|key| plain.clone().with_emote_key(*key));
        let mut failure = String::new();
        for options in std::iter::once(plain.clone()).chain(keys) {
            match EmoteRuntime::from_bytes(&bytes, options) {
                Ok(mut initial) => {
                    let textures = decode_textures(&initial);
                    initial.drop_textures();
                    return Ok(Self {
                        textures,
                        ..Self::new(initial)
                    });
                }
                Err(error) => failure = error.to_string(),
            }
        }
        Err(Error::message(format!("モデルを開けません: {name} ({failure})")))
    }

    /// 画像。
    pub fn texture(&self, index: u32) -> Option<Bitmap> {
        if let Some((start, part)) = self.parts.iter().rev().find(|(start, _)| *start <= index) {
            return part.texture(index - start);
        }
        self.textures.get(&index).cloned()
    }

    /// スクリプトに見せる、モデルの説明。画像や骨組みは含まない。
    pub fn description(&self) -> Value {
        let describe = || {
            let dictionary = Object::dictionary();
            for (name, value) in self.initial.root().as_object().unwrap_or_default() {
                if !matches!(name.as_str(), "object" | "source") {
                    dictionary.define(name, convert(value));
                }
            }
            dictionary.into()
        };
        self.description.get_or_init(describe).clone()
    }
}

/// すべての画像を画素に直す。
fn decode_textures(runtime: &EmoteRuntime) -> HashMap<u32, Bitmap> {
    let sources = runtime.texture_sources().values();
    sources
        .filter_map(|source| Some((source.resource_index, decode_texture(runtime, source)?)))
        .collect()
}

fn decode_texture(runtime: &EmoteRuntime, source: &EmoteTextureSource) -> Option<Bitmap> {
    let bytes = runtime.texture_bytes(source.resource_index)?;
    let format = source.format.as_deref().unwrap_or("RGBA8");
    let count = source.width as usize * source.height as usize;
    let pixels: Vec<u32> = match format {
        "RGBA8" if bytes.len() >= count * 4 => bytes[..count * 4]
            .par_chunks_exact(4)
            .map(|pixel| u32::from_le_bytes(pixel.try_into().expect("4 バイト")))
            .collect(),
        "A8L8" if bytes.len() >= count * 2 => bytes[..count * 2]
            .par_chunks_exact(2)
            .map(|pixel| (u32::from(pixel[1]) << 24) | (u32::from(pixel[0]) * 0x01_0101))
            .collect(),
        _ => {
            engine().log(&format!(
                "未対応のモデル画像: {format} {}x{} {:?}",
                source.width, source.height, source.compress
            ));
            return None;
        }
    };
    Some(Bitmap::from_pixels(
        source.width as i32,
        source.height as i32,
        pixels,
    ))
}

fn convert(value: &PsbValue) -> Value {
    match value {
        PsbValue::Bool(value) => i64::from(*value).into(),
        PsbValue::Int(value) => (*value).into(),
        PsbValue::Float(value) => f64::from(*value).into(),
        PsbValue::Double(value) => (*value).into(),
        PsbValue::String(text) => text.as_str().into(),
        PsbValue::List(list) => Object::array(list.iter().map(convert).collect()).into(),
        PsbValue::Object(members) => {
            let dictionary = Object::dictionary();
            members
                .iter()
                .for_each(|(name, value)| dictionary.define(name, convert(value)));
            dictionary.into()
        }
        _ => Value::Void,
    }
}
