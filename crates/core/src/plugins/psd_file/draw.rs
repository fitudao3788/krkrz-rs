//! 今のレイヤーの状態からの、画像の合成。

use std::sync::{Arc, Mutex, PoisonError};

use krkrz_graphics::{
    Bitmap,
    psd::composite::{Options, Stats},
};
use krkrz_tjs2::{Call, ClassBuilder, Error, Result, Value};
use rayon::{ThreadPool, ThreadPoolBuilder};

use super::{
    PsdFile,
    convert::{dictionary, elements, int, member, number_or_none},
    layer, psd, screen, show,
};
use crate::{engine::engine, storage::layer_name};

/// `ltAlpha`。
const ALPHA_LAYER: i64 = 2;

/// スクリプトで数を決めたときに使うスレッド。
static THREADS: Mutex<Option<Arc<ThreadPool>>> = Mutex::new(None);

fn threads() -> Option<Arc<ThreadPool>> {
    THREADS.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn set_threads(count: usize) {
    let pool = ThreadPoolBuilder::new().num_threads(count).build();
    let pool = pool.ok().filter(|_| count > 0).map(Arc::new);
    *THREADS.lock().unwrap_or_else(PoisonError::into_inner) = pool;
}

pub fn in_threads<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    match threads() {
        Some(pool) => pool.install(work),
        None => work(),
    }
}

/// `value` のレイヤーを `image` に置き換えて、`place` に動かす。
pub fn show_at(value: &Value, image: &Bitmap, place: (i32, i32)) -> Result<()> {
    let (target, screen) = screen(value)?;
    target.set("left", int(place.0))?;
    target.set("top", int(place.1))?;
    target.set("type", int(ALPHA_LAYER))?;
    show(&target, &screen, image)
}

struct Request {
    options: Options,
    keeps_parts: bool,
}

fn background(color: &Value) -> Result<Option<[u8; 3]>> {
    if color.is_void() {
        return Ok(None);
    }
    let [_, color @ ..] = (color.int()? as u32).to_be_bytes();
    Ok(Some(color))
}

/// 効果を描くかどうかか、細かく指定する辞書を読む。
fn request(value: &Value) -> Result<Request> {
    let mut options = Options::default();
    let mut keeps_parts = false;
    let Some(object) = value.as_object().filter(|object| object.is_dictionary()) else {
        options.draws_effects = value.is_void() || value.int()? != 0;
        return Ok(Request { options, keeps_parts });
    };
    for (name, flag) in [
        ("effects", &mut options.draws_effects),
        ("draft", &mut options.is_draft),
        ("cache", &mut keeps_parts),
    ] {
        if let Some(value) = member(value, name)? {
            *flag = value.int()? != 0;
        }
    }
    options.background = background(&object.get("background")?)?;
    let array = |name: &str, message: &str| match member(value, name)? {
        Some(value) => elements(&value).ok_or_else(|| Error::message(message)),
        None => Ok(Vec::new()),
    };
    let visible = array("visible", "visible must be an array indexed by layer number")?;
    for (index, value) in visible.iter().enumerate().filter(|(_, value)| !value.is_void()) {
        options.visibility.insert(index, value.int()? != 0);
    }
    for value in array("no_effects", "no_effects must be an array of layer numbers")? {
        options.plain.extend(usize::try_from(value.int()?));
    }
    Ok(Request { options, keeps_parts })
}

fn stats(stats: &Stats) -> Value {
    let count = |count: usize| int(count as i64);
    dictionary([
        ("skipped_adjustments", count(stats.skipped_adjustments)),
        ("unsupported_clip_base", int(0)),
        ("unsupported_effects", count(stats.unsupported_effects)),
        ("draft_skipped", count(stats.draft_skipped)),
        ("cache_hits", count(stats.cache_hits)),
        ("cache_misses", count(stats.cache_misses)),
        ("reused_top_level", count(stats.reused)),
    ])
    .into()
}

fn composite(call: &Call) -> Result<Value> {
    screen(call.arg(0))?;
    let psd = psd(call)?;
    let mut request = request(call.arg(1))?;
    if request.options.background.is_none() {
        request.options.background = background(call.arg(2))?;
    }
    let file = call.native::<PsdFile>()?;
    let result = {
        let cache = &mut *file.cache.borrow_mut();
        let cache = request.keeps_parts.then_some(cache);
        in_threads(|| psd.composite(&request.options, cache))
    };
    let (image, counts) = result.ok_or_else(|| Error::message("cannot composite this document"))?;
    show_at(call.arg(0), &image, (0, 0))?;
    Ok(stats(&counts))
}

fn render_layer(call: &Call) -> Result<Value> {
    let (target, _) = screen(call.arg(0))?;
    let psd = psd(call)?;
    let index: i64 = call.get(1)?;
    let layer = layer(&psd, index)?;
    let options = request(call.arg(2))?.options;
    let Some((image, place)) = in_threads(|| psd.render_layer(index as usize, &options)) else {
        return Ok(int(false));
    };
    show_at(call.arg(0), &image, place)?;
    target.set("name", layer_name(layer).as_str())?;
    Ok(int(true))
}

fn layer_at(call: &Call) -> Result<Value> {
    let psd = psd(call)?;
    let point = (call.get(0)?, call.get(1)?);
    let request = request(call.arg(2))?;
    let least = call.get_or::<i64>(3, 1)?.clamp(1, 255) as u8;
    let file = call.native::<PsdFile>()?;
    let mut cache = file.cache.borrow_mut();
    let found = psd.layer_at(point, &request.options, &mut cache, least);
    if !request.keeps_parts {
        cache.clear();
    }
    Ok(number_or_none(found))
}

pub fn register(class: ClassBuilder) -> ClassBuilder {
    class
        .method("getComposite", composite)
        .method("renderLayer", render_layer)
        .method("layerAt", layer_at)
        .method("clearCompositeCache", |call| {
            call.native::<PsdFile>()?.cache.borrow_mut().clear();
            Ok(Value::Void)
        })
        .method("setCompositeCacheLimit", |call| {
            let limit = usize::try_from(call.get::<i64>(0)?).unwrap_or(0);
            call.native::<PsdFile>()?.cache.borrow_mut().set_limit(limit);
            Ok(Value::Void)
        })
        .method("getCompositeCacheInfo", |call| {
            let file = call.native::<PsdFile>()?;
            let cache = file.cache.borrow();
            let info = [
                ("bytes", cache.bytes()),
                ("limit", cache.limit()),
                ("entries", cache.count()),
            ];
            Ok(dictionary(info.map(|(name, value)| (name, int(value as i64)))).into())
        })
        .static_method("setThreads", |call| {
            set_threads(usize::try_from(call.get::<i64>(0)?).unwrap_or(0));
            Ok(Value::Void)
        })
        .static_method("getThreads", |_| {
            let count = threads().map_or_else(rayon::current_num_threads, |pool| pool.current_num_threads());
            Ok(int(count as i64))
        })
        .static_method("clearStorageCache", |_| {
            engine().storage.borrow_mut().forget_photoshop();
            Ok(Value::Void)
        })
}
