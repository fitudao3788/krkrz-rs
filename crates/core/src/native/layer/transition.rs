//! 切り替え効果の開始、進行、終了。

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

use krkrz_graphics::{
    Bitmap, PixelMode, Rect,
    color_map::Surface,
    load::load_mask,
    transition::{AlphaKind, Effect, Renderer, Side, Stay, Transition},
};
use krkrz_tjs2::{Error, Object, Result, Value, call_value};

use super::Layer;
use crate::{engine::engine, events::report};

pub struct Options {
    values: Value,
    pub alpha: AlphaKind,
    pub size: (i32, i32),
    /// レイヤーの種類を表す、スクリプトでの番号。
    pub layer_type: i64,
}

impl Options {
    pub fn values(&self) -> &Value {
        &self.values
    }

    pub fn get(&self, name: &str) -> Value {
        self.values
            .as_object()
            .and_then(|object| object.get(name).ok())
            .unwrap_or_default()
    }

    pub fn int(&self, name: &str, default: i64) -> Result<i64> {
        let value = self.get(name);
        if value.is_void() { Ok(default) } else { value.int() }
    }

    pub fn real(&self, name: &str, default: f64) -> Result<f64> {
        let value = self.get(name);
        if value.is_void() {
            Ok(default)
        } else {
            value.real()
        }
    }

    pub fn duration(&self) -> Result<u64> {
        let time = self.get("time");
        if time.is_void() {
            return Err(Error::message("切り替え効果の time が指定されていません"));
        }
        Ok(time.int()?.max(2) as u64)
    }

    pub fn rule(&self) -> Result<krkrz_graphics::Mask> {
        let name = self.get("rule");
        if name.is_void() {
            return Err(Error::message("切り替え効果の rule が指定されていません"));
        }
        let engine = engine();
        let bytes = engine.images.read(&name.string()?.to_string())?;
        Ok(load_mask(&bytes, PixelMode::Gray)?)
    }
}

/// 効果の名前から、描く処理を作る。
pub type Provider = Rc<dyn Fn(&Options) -> Result<Box<dyn Renderer>>>;

/// Rust で作った効果の `Provider`。
pub type BuiltIn = fn(&Options) -> Result<Box<dyn Renderer>>;

pub struct Transitions {
    running: RefCell<Vec<Weak<Layer>>>,
    providers: RefCell<HashMap<String, Provider>>,
}

impl Default for Transitions {
    fn default() -> Self {
        let providers: [(&str, BuiltIn); 3] = [
            ("crossfade", |options| simple(options, Effect::CrossFade)),
            ("universal", |options| {
                let effect = Effect::Universal {
                    rule: options.rule()?,
                    vague: options.int("vague", 64)? as i32,
                };
                simple(options, effect)
            }),
            ("scroll", |options| {
                let from = match options.int("from", 0)? {
                    0 => Side::Left,
                    1 => Side::Top,
                    2 => Side::Right,
                    _ => Side::Bottom,
                };
                let stay = match options.int("stay", 0)? {
                    0 => Stay::Neither,
                    1 => Stay::Before,
                    _ => Stay::After,
                };
                simple(options, Effect::Scroll { from, stay })
            }),
        ];
        Self {
            running: RefCell::default(),
            providers: RefCell::new(
                providers
                    .map(|(name, provider)| (name.to_owned(), Rc::new(provider) as Provider))
                    .into(),
            ),
        }
    }
}

fn simple(options: &Options, effect: Effect) -> Result<Box<dyn Renderer>> {
    Ok(Box::new(Transition {
        effect,
        alpha: options.alpha,
        duration: options.duration()?,
    }))
}

impl Transitions {
    pub fn add_provider(&self, name: &str, provider: Provider) {
        self.providers.borrow_mut().insert(name.into(), provider);
    }

    pub fn remove_provider(&self, name: &str) {
        self.providers.borrow_mut().remove(name);
    }

    /// 動いている効果をすべて進める。
    pub fn advance(&self, now: u64) {
        let running = self.running.take();
        for layer in running.iter().filter_map(Weak::upgrade) {
            report(layer.advance_transition(now).map(|()| Value::Void), "transition");
            if layer.transition.borrow().is_some() {
                self.running.borrow_mut().push(Rc::downgrade(&layer));
            }
        }
    }
}

pub struct Running {
    pub with_children: bool,
    renderer: Box<dyn Renderer>,
    source: Rc<Layer>,
    /// 終わるまで、スクリプト側のオブジェクトが消えないようにする。
    objects: [Option<Object>; 2],
    started: Option<u64>,
    elapsed: Cell<u64>,
    /// 時刻を返すスクリプトの関数。
    clock: Value,
    updates_itself: bool,
    images: RefCell<Option<(Bitmap, Bitmap)>>,
}

impl Running {
    pub fn render(&self, layer: &Layer, area: Rect) -> Bitmap {
        let render =
            |before: &Bitmap, after: &Bitmap| self.renderer.render(before, after, area, self.elapsed.get());
        let image = |layer: &Layer| match self.with_children {
            true => layer.composite_without_transition(),
            false => layer.own_image(layer.bounds()),
        };
        if self.updates_itself {
            return render(&image(layer), &image(&self.source));
        }
        let mut images = self.images.borrow_mut();
        let (before, after) = images.get_or_insert_with(|| (image(layer), image(&self.source)));
        render(before, after)
    }

    fn time(&self, now: u64) -> Result<u64> {
        if self.clock.is_void() {
            return Ok(now);
        }
        Ok(call_value(&self.clock, None, &[])?.int()?.max(0) as u64)
    }
}

impl Layer {
    pub(super) fn start_transition(
        &self,
        name: &str,
        with_children: bool,
        source: Option<Rc<Layer>>,
        options: Value,
    ) -> Result<()> {
        if self.transition.borrow().is_some() {
            return Err(Error::message("先に、動いている切り替え効果を止めてください"));
        }
        let source = source.ok_or_else(|| Error::message("切り替え元のレイヤーを指定してください"))?;
        let has_images = self.image.bounds().is_some() && source.image.bounds().is_some();
        if !with_children && !has_images {
            return Err(Error::message(
                "切り替え元と切り替え先のレイヤーには画像が必要です",
            ));
        }
        let engine = engine();
        let provider = engine.transitions.providers.borrow().get(name).cloned();
        let provider =
            provider.ok_or_else(|| Error::message(format!("切り替え効果 {name} が見つかりません")))?;
        let alpha = match self.kind.get().surface() {
            Surface::Opaque { .. } => AlphaKind::Opaque,
            Surface::Alpha => AlphaKind::Alpha,
            Surface::AddAlpha => AlphaKind::AddAlpha,
        };
        let options = Options {
            values: options,
            alpha,
            size: self.size(),
            layer_type: self.kind.get().0,
        };
        if self.size() != source.size() {
            return Err(Error::message(
                "切り替え元と切り替え先のレイヤーの大きさが違います",
            ));
        }
        let running = Running {
            with_children,
            renderer: provider(&options)?,
            objects: [self.owner(), source.owner()],
            started: None,
            elapsed: Cell::new(0),
            clock: options.get("callback"),
            updates_itself: options.get("selfupdate").truthy(),
            images: RefCell::default(),
            source: source.clone(),
        };
        source.transition_target.replace(self.myself.clone());
        self.transition.replace(Some(running));
        engine.transitions.running.borrow_mut().push(self.myself.clone());
        self.update_all();
        Ok(())
    }

    fn advance_transition(&self, now: u64) -> Result<()> {
        let is_finished = {
            let mut transition = self.transition.borrow_mut();
            let Some(running) = transition.as_mut() else {
                return Ok(());
            };
            let time = running.time(now)?;
            let started = *running.started.get_or_insert(time);
            running.elapsed.set(time.saturating_sub(started));
            running.renderer.is_finished(running.elapsed.get())
        };
        if is_finished || !self.is_node_visible() {
            return self.stop_transition();
        }
        self.update_all();
        Ok(())
    }

    pub(super) fn stop_transition(&self) -> Result<()> {
        let Some(running) = self.transition.take() else {
            return Ok(());
        };
        let source = &running.source;
        source.transition_target.replace(Weak::new());
        self.composite.replace(None);
        if self.is_shut_down.get() || source.is_shut_down.get() {
            self.update_all();
            return Ok(());
        }
        let place = |layer: &Layer| (layer.left.get(), layer.top.get(), layer.visible.get());
        let (own_place, source_place) = (place(self), place(source));
        self.exchange(source, !running.with_children)?;
        for (layer, (left, top, visible)) in [(self, source_place), (source, own_place)] {
            layer.set_position(left, top)?;
            layer.set_visible(visible)?;
        }
        self.fire("onTransitionCompleted", &running.objects.clone().map(Value::from))
    }
}
