//! レイヤーを重ねて、Photoshop で見えるとおりの画像を作る。
//!
//! 計算の仕方は wamsoft の psdparse (MIT) にならっている。

mod adjust;
pub mod blend;
mod cache;
pub mod color;
mod effects;
mod gradient;
mod pattern;
mod plane;
mod surface;

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

use adjust::Adjustment;
use blend::{Mode, Paint, alphas, apply_mask, approach, content_area, unpack};
pub use cache::Cache;
use cache::{Entry, Kind, Signature};
use effects::{Effects, Subject};
use surface::{Surface, join_masks};

use super::{Layer, LayerKind, Psd};
use crate::{Bitmap, Rect};

/// 合成できる画素の数の上限。
const MAX_PIXELS: i64 = 1 << 28;

#[derive(Clone, Debug)]
pub struct Options {
    pub draws_effects: bool,
    /// 赤、緑、青。なければ透明。
    pub background: Option<[u8; 3]>,
    /// 表示するかどうかを、レイヤーの設定と変えるもの。
    pub visibility: HashMap<usize, bool>,
    /// 効果を描かないレイヤー。
    pub plain: HashSet<usize>,
    /// 時間のかかる効果や色調補正を省くか。
    pub is_draft: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            draws_effects: true,
            background: None,
            visibility: HashMap::new(),
            plain: HashSet::new(),
            is_draft: false,
        }
    }
}

/// 描けなかったものなどの数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub skipped_adjustments: usize,
    pub unsupported_effects: usize,
    pub draft_skipped: usize,
    pub cache_hits: usize,
    pub cache_misses: usize,
    /// 前の結果をそのまま使えた、いちばん上の階層のレイヤーの数。
    pub reused: usize,
}

impl Stats {
    fn add(&mut self, other: &Self) {
        self.skipped_adjustments += other.skipped_adjustments;
        self.unsupported_effects += other.unsupported_effects;
        self.draft_skipped += other.draft_skipped;
    }

    /// `before` より後に数えた分。使い回しの数は含めない。
    fn since(&self, before: &Self) -> Self {
        Self {
            skipped_adjustments: self.skipped_adjustments - before.skipped_adjustments,
            unsupported_effects: self.unsupported_effects - before.unsupported_effects,
            draft_skipped: self.draft_skipped - before.draft_skipped,
            ..Self::default()
        }
    }
}

/// レイヤーと、その形に切り抜いて重ねるもの。
struct Unit {
    base: usize,
    clipped: Vec<usize>,
}

impl Unit {
    fn last(&self) -> usize {
        self.clipped.last().copied().unwrap_or(self.base)
    }
}

/// 別の画像に描いて、後から重ねる範囲。
struct Target<'a> {
    image: &'a mut Bitmap,
    /// 画像の左上の、文書での座標。
    place: (i32, i32),
    /// 描いてよいところ。
    clip: Option<&'a [u8]>,
}

struct Compositor<'a> {
    psd: &'a Psd,
    options: &'a Options,
    stats: Stats,
    cache: Option<&'a mut Cache>,
    /// フォルダーごとに入っている、レイヤーの番号。下から順に並ぶ。
    children: HashMap<Option<usize>, Vec<usize>>,
    /// 描いている途中のフォルダーの、描き始める前の画像。下が透けないものは `None`。
    scopes: Vec<Option<Bitmap>>,
    background: Option<Bitmap>,
    effects: RefCell<HashMap<usize, Option<Rc<Effects>>>>,
    /// 省いたことを数え終えたレイヤー。
    counted: HashSet<usize>,
}

fn flag(layer: &Layer, key: &[u8; 4], default: u8) -> u8 {
    let block = layer.block(key);
    block
        .and_then(|block| block.content.first().copied())
        .unwrap_or(default)
}

/// 下にあるものを隠すか。1 はフォルダーの始まりまで、2 は背景まで。
fn knockout(layer: &Layer) -> u8 {
    flag(layer, b"knko", 0)
}

/// 描かない色の番号。
fn excluded_channels(layer: &Layer) -> Vec<usize> {
    let content = layer.block(b"brst").map_or(&[][..], |block| &block.content[..]);
    let (channels, _) = content.as_chunks::<4>();
    let channels = channels.iter().map(|bytes| u32::from_be_bytes(*bytes) as usize);
    channels.filter(|channel| *channel < 3).collect()
}

fn unit(value: u8) -> f32 {
    f32::from(value) / 255.0
}

/// 覆っているところを、完全に覆っていることにする。
fn covered(mask: &[u8]) -> Vec<u8> {
    mask.iter()
        .map(|value| if *value == 0 { 0 } else { 255 })
        .collect()
}

fn is_pass_through(layer: &Layer) -> bool {
    &layer.blend == b"pass"
}

fn opacity(layer: &Layer) -> f32 {
    unit(layer.opacity) * unit(layer.fill_opacity)
}

/// アートボードの範囲と背景の色。
fn artboard(layer: &Layer) -> Option<(Rect, u32)> {
    let keys = [b"artb", b"artd", b"abdd"].into_iter();
    let info = keys.filter_map(|key| layer.descriptor(key, 4)).next()?;
    let sides = info.child("artboardRect");
    let side = |name: &str| sides.and_then(|sides| sides.number(name)).unwrap_or(0.0);
    let area = Rect {
        left: side("Left").floor() as i32,
        top: side("Top ").floor() as i32,
        right: side("Rght").ceil() as i32,
        bottom: side("Btom").ceil() as i32,
    };
    let background = match (info.integer("artboardBackgroundType"), info.child("Clr ")) {
        (Some(2), _) => 0xff00_0000,
        (Some(3), _) => 0,
        (Some(4), Some(color)) => {
            let [red, green, blue] = color::read_color(Some(color));
            u32::from_be_bytes([255, red, green, blue])
        }
        _ => 0xffff_ffff,
    };
    Some((area, background))
}

impl<'a> Compositor<'a> {
    fn new(psd: &'a Psd, options: &'a Options, cache: Option<&'a mut Cache>) -> Self {
        let mut children: HashMap<_, Vec<usize>> = HashMap::new();
        for (index, layer) in psd.layers.iter().enumerate() {
            if layer.kind != LayerKind::Hidden {
                children.entry(layer.parent).or_default().push(index);
            }
        }
        Self {
            psd,
            options,
            stats: Stats::default(),
            cache,
            children,
            scopes: Vec::new(),
            background: None,
            effects: RefCell::default(),
            counted: HashSet::new(),
        }
    }

    fn layer(&self, index: usize) -> &'a Layer {
        &self.psd.layers[index]
    }

    fn canvas(&self) -> Bitmap {
        Bitmap::new(self.psd.width, self.psd.height, 0)
    }

    fn is_visible(&self, index: usize) -> bool {
        let shown = self.options.visibility.get(&index).copied();
        shown.unwrap_or_else(|| self.layer(index).is_visible())
    }

    /// 入っているフォルダーも含めて、見えているか。
    fn is_shown(&self, index: usize) -> bool {
        let mut current = Some(index);
        std::iter::from_fn(|| {
            let index = current?;
            current = self.layer(index).parent;
            Some(index)
        })
        .all(|index| self.is_visible(index))
    }

    fn units(&self, parent: Option<usize>) -> Vec<Unit> {
        let mut units: Vec<Unit> = Vec::new();
        for &index in self.children.get(&parent).into_iter().flatten() {
            match units.last_mut() {
                Some(unit) if self.layer(index).is_clipped => unit.clipped.push(index),
                _ => units.push(Unit {
                    base: index,
                    clipped: Vec::new(),
                }),
            }
        }
        units
    }

    /// 描く設定になっている効果。
    fn active_effects(&self, index: usize) -> Option<Rc<Effects>> {
        let options = self.options;
        if !options.draws_effects || options.is_draft || options.plain.contains(&index) {
            return None;
        }
        self.effects_of(index)
    }

    fn effects_of(&self, index: usize) -> Option<Rc<Effects>> {
        let mut known = self.effects.borrow_mut();
        let effects = known.entry(index);
        effects
            .or_insert_with(|| Effects::read(self.psd, self.layer(index)).map(Rc::new))
            .clone()
    }

    /// 描く効果。描けないものや省いたものを数える。
    fn use_effects(&mut self, index: usize) -> Option<Rc<Effects>> {
        let options = self.options;
        let effects = self.active_effects(index);
        let is_skipped = options.is_draft && options.draws_effects && !options.plain.contains(&index);
        if (effects.is_some() || is_skipped) && self.counted.insert(index) {
            if let Some(effects) = &effects {
                self.stats.unsupported_effects += effects.unsupported;
            } else if self.effects_of(index).is_some() {
                self.stats.draft_skipped += 1;
            }
        }
        effects
    }

    fn skips_adjustment(&mut self, index: usize) -> bool {
        if self.options.is_draft && self.counted.insert(index) {
            self.stats.draft_skipped += 1;
        }
        self.options.is_draft
    }

    fn render_children(&mut self, parent: Option<usize>, canvas: &mut Bitmap, passes_through: bool) {
        if parent.is_some() {
            self.scopes.push(passes_through.then(|| canvas.clone()));
        }
        for unit in self.units(parent) {
            self.render_unit(&unit, canvas);
        }
        if parent.is_some() {
            self.scopes.pop();
        }
    }

    /// 文書全体。前と同じところまでは、覚えてある結果から始める。
    fn render_all(&mut self, canvas: &mut Bitmap) {
        /// 途中の結果を残す数の上限。
        const SNAPSHOTS: usize = 16;
        let Some(limit) = self.cache.as_ref().map(|cache| cache.limit()) else {
            self.render_children(None, canvas, false);
            return;
        };
        let units = self.units(None);
        let mut total = Stats::default();
        for (number, unit) in units.iter().enumerate().rev() {
            let signature = self.signature(0..unit.last() + 1, true);
            let cache = self.cache.as_mut();
            let entry = cache.and_then(|cache| cache.find(Kind::Prefix, unit.last(), &signature));
            if let Some(entry) = entry {
                *canvas = entry.image.clone();
                total = entry.stats;
                self.stats.add(&total);
                self.stats.reused = number + 1;
                break;
            }
        }
        let size = size_of_val(canvas.pixels()).max(1);
        let count = (limit / 2 / size).clamp(1, SNAPSHOTS);
        let step = units.len().div_ceil(count).max(1);
        for (number, unit) in units.iter().enumerate().skip(self.stats.reused) {
            let before = self.stats;
            self.render_unit(unit, canvas);
            total.add(&self.stats.since(&before));
            if (number + 1) % step == 0 || number + 1 == units.len() {
                let signature = self.signature(0..unit.last() + 1, true);
                if let Some(cache) = &mut self.cache {
                    let entry = Entry::new(signature, (0, 0), canvas.clone(), total);
                    cache.keep(Kind::Prefix, unit.last(), entry);
                }
            }
        }
    }

    /// 結果に影響するものを並べる。
    fn signature(&self, layers: std::ops::Range<usize>, has_background: bool) -> Signature {
        let (psd, options) = (self.psd, self.options);
        let mut signature = Signature {
            values: vec![
                psd.width.into(),
                psd.height.into(),
                psd.layers.len() as i64,
                options.draws_effects.into(),
                options.is_draft.into(),
            ],
            contents: Vec::new(),
        };
        if has_background {
            let color = options
                .background
                .map(|[red, green, blue]| u32::from_be_bytes([1, red, green, blue]));
            signature.values.push(color.unwrap_or(0).into());
        }
        for index in layers {
            let layer = self.layer(index);
            let area = layer.area;
            signature.values.extend([
                layer.kind as i64,
                self.is_visible(index).into(),
                options.plain.contains(&index).into(),
                layer.opacity.into(),
                layer.fill_opacity.into(),
                layer.is_clipped.into(),
                u32::from_be_bytes(layer.blend).into(),
                area.left.into(),
                area.top.into(),
                area.right.into(),
                area.bottom.into(),
                layer.parent.map_or(-1, |parent| parent as i64),
                layer.channels.len() as i64,
            ]);
            signature.contents.push(layer.mask_bytes.clone());
            let channels = layer.channels.iter().map(|channel| &channel.content);
            let blocks = layer.blocks.iter().map(|block| &block.content);
            signature.contents.extend(channels.chain(blocks).cloned());
        }
        signature
    }

    /// フォルダーに入っているもののうち、いちばん下の番号。
    fn first_within(&self, folder: usize) -> usize {
        let children = self.children.get(&Some(folder)).into_iter().flatten();
        let firsts = children.map(|&child| match self.layer(child).kind {
            LayerKind::Folder => self.first_within(child),
            _ => child,
        });
        firsts.min().unwrap_or(folder)
    }

    /// 下と混ぜずに描いた、フォルダーの中身。
    fn render_isolated(&mut self, folder: usize) -> Bitmap {
        let mut canvas = self.canvas();
        if self.cache.is_none() {
            self.render_children(Some(folder), &mut canvas, false);
            return canvas;
        }
        let signature = self.signature(self.first_within(folder)..folder, false);
        let cache = self.cache.as_mut();
        if let Some(entry) = cache.and_then(|cache| cache.find(Kind::Group, folder, &signature)) {
            canvas.copy(entry.place.0, entry.place.1, &entry.image, entry.image.bounds());
            let stats = entry.stats;
            self.stats.add(&stats);
            self.stats.cache_hits += 1;
            return canvas;
        }
        let before = self.stats;
        self.render_children(Some(folder), &mut canvas, false);
        self.stats.cache_misses += 1;
        let area = content_area(&canvas);
        let entry = Entry::new(
            signature,
            (area.left, area.top),
            canvas.crop(area),
            self.stats.since(&before),
        );
        if let Some(cache) = &mut self.cache {
            cache.keep(Kind::Group, folder, entry);
        }
        canvas
    }

    /// 通過のフォルダーを、下と混ぜずに描いてから重ねても同じになるか。
    fn is_isolatable(&self, folder: usize) -> bool {
        self.units(Some(folder)).iter().all(|unit| {
            let base = self.layer(unit.base);
            std::iter::once(&unit.base)
                .chain(&unit.clipped)
                .filter(|index| self.is_visible(**index))
                .all(|&index| {
                    let layer = self.layer(index);
                    if layer.kind == LayerKind::Adjust
                        || knockout(layer) != 0
                        || !excluded_channels(layer).is_empty()
                        || self.active_effects(index).is_some()
                    {
                        return false;
                    }
                    if layer.kind == LayerKind::Folder {
                        if artboard(layer).is_some() {
                            return false;
                        }
                        return if is_pass_through(layer) {
                            unit.clipped.is_empty()
                                && layer.opacity == 255
                                && layer.fill_opacity == 255
                                && self.whole_mask(layer).is_none()
                                && self.is_isolatable(index)
                        } else {
                            &layer.blend == b"norm"
                        };
                    }
                    let is_inside = index != unit.base && flag(base, b"clbl", 1) != 0;
                    is_inside || &layer.blend == b"norm"
                })
        })
    }

    fn render_unit(&mut self, unit: &Unit, canvas: &mut Bitmap) {
        let layer = self.layer(unit.base);
        if !self.is_visible(unit.base) {
            return;
        }
        match layer.kind {
            LayerKind::Folder if unit.clipped.is_empty() => self.render_folder(unit.base, canvas),
            LayerKind::Folder => self.render_clipping_folder(unit, canvas),
            LayerKind::Adjust => self.render_adjustment(unit, canvas),
            _ => self.render_layer(unit, canvas),
        }
    }

    fn render_adjustment(&mut self, unit: &Unit, canvas: &mut Bitmap) {
        let layer = self.layer(unit.base);
        if self.skips_adjustment(unit.base) {
            return;
        }
        if unit.clipped.is_empty() {
            self.adjust(layer, canvas, None);
            return;
        }
        let mut group = canvas.clone();
        match Adjustment::read(layer) {
            Some(adjustment) => adjustment.apply(&mut group),
            None => self.stats.skipped_adjustments += 1,
        }
        let mask = self.whole_mask(layer);
        let whole = vec![255; canvas.pixels().len()];
        self.render_clipped(&unit.clipped, &mut group, mask.as_ref().unwrap_or(&whole));
        self.apply_adjusted(layer, canvas, &group, mask.as_deref());
    }

    /// 下にあるものの色を変える。
    fn adjust(&mut self, layer: &Layer, canvas: &mut Bitmap, clip: Option<&[u8]>) {
        let Some(adjustment) = Adjustment::read(layer) else {
            self.stats.skipped_adjustments += 1;
            return;
        };
        let mut adjusted = canvas.clone();
        adjustment.apply(&mut adjusted);
        let mask = join_masks(self.whole_mask(layer), clip.map(<[u8]>::to_vec));
        self.apply_adjusted(layer, canvas, &adjusted, mask.as_deref());
    }

    fn apply_adjusted(&self, layer: &Layer, canvas: &mut Bitmap, adjusted: &Bitmap, mask: Option<&[u8]>) {
        let mut adjusted = adjusted.clone();
        adjusted
            .pixels_mut()
            .iter_mut()
            .for_each(|pixel| *pixel |= 0xff00_0000);
        let paint = Paint::new(Mode::from_key(&layer.blend), opacity(layer)).atop();
        paint.draw(canvas, &adjusted, (0, 0), mask);
    }

    fn render_layer(&mut self, unit: &Unit, canvas: &mut Bitmap) {
        let (index, layer) = (unit.base, self.layer(unit.base));
        let Some(surface) = self.surface(layer) else {
            return;
        };
        let bounds = canvas.bounds();
        if knockout(layer) != 0 {
            self.knock_out(canvas, &surface.spread_cover(bounds), layer);
        }
        let mode = Mode::from_key(&layer.blend);
        let paint = Paint::new(mode, unit_opacity(layer)).with_fill(unit_fill(layer));
        if unit.clipped.is_empty() {
            self.draw_surface(index, &surface, Target::whole(canvas), paint);
            return;
        }
        let clip = surface.spread_alphas(bounds);
        let line = self.stroke_surface(layer, bounds);
        if flag(layer, b"clbl", 1) == 0 {
            // 切り抜いたものを、それぞれの合成方法で直接重ねる。
            self.draw_surface(index, &surface, Target::whole(canvas), paint);
            self.render_clipped(&unit.clipped, canvas, &clip);
            if let Some(line) = line {
                Paint::new(mode, opacity(layer)).draw(canvas, &line, (0, 0), None);
            }
            return;
        }
        let fill = Paint::new(Mode::Normal, unit_fill(layer));
        let mut group = self.canvas();
        if self.use_effects(index).is_some() {
            // 効果は、切り抜いたものを重ねた後の中身に付ける。
            fill.draw(&mut group, &surface.image, surface.place, None);
            self.render_clipped(&unit.clipped, &mut group, &clip);
            let content = Surface {
                image: group,
                place: (0, 0),
                shape: Some(surface.spread_cover(bounds)),
            };
            self.draw_surface(index, &content, Target::whole(canvas), paint.with_fill(1.0));
            return;
        }
        let own = Paint::new(Mode::Normal, 1.0).with_fill(unit_fill(layer));
        self.draw_surface(index, &surface, Target::whole(&mut group), own);
        self.render_clipped(&unit.clipped, &mut group, &clip);
        if let Some(line) = line {
            fill.draw(&mut group, &line, (0, 0), None);
        }
        paint.with_fill(1.0).draw(canvas, &group, (0, 0), None);
    }

    /// 効果を付けて重ねる。
    fn draw_surface(&mut self, index: usize, surface: &Surface, target: Target, paint: Paint) {
        let layer = self.layer(index);
        let Target {
            image: canvas,
            place,
            clip,
        } = target;
        let excluded = excluded_channels(layer);
        let before = (!excluded.is_empty()).then(|| canvas.clone());
        let effects = self.use_effects(index);
        let at = (surface.place.0 - place.0, surface.place.1 - place.1);
        let area = surface.image.bounds().offset(surface.place.0, surface.place.1);
        let draw = |canvas: &mut Bitmap, paint: Paint| {
            let Some(effects) = &effects else {
                paint.draw(canvas, &surface.image, at, None);
                return;
            };
            let line = self.stroke_surface(layer, area);
            let subject = Subject {
                image: &surface.image,
                place: at,
                shape: surface.shape.as_deref(),
                line: line.as_ref(),
                document: [
                    -place.0,
                    -place.1,
                    self.psd.width - place.0,
                    self.psd.height - place.1,
                ]
                .map(f64::from),
            };
            effects.draw(canvas, &subject, paint);
        };
        if let Some(clip) = clip {
            // 効果を付けたら、塗りの不透明度はもう反映されている。
            let (inner, outer) = if effects.is_some() {
                (paint.fill, 1.0)
            } else {
                (1.0, paint.fill)
            };
            let mut own = Bitmap::new(canvas.width(), canvas.height(), 0);
            draw(&mut own, Paint::new(Mode::Normal, 1.0).with_fill(inner));
            let paint = paint.with_fill(outer).atop();
            paint.draw(canvas, &own, (0, 0), Some(&covered(clip)));
        } else {
            draw(canvas, paint);
        }
        if let Some(before) = before {
            let kept = excluded
                .iter()
                .fold(0, |mask, channel| mask | 0xff_0000 >> (channel * 8));
            for (pixel, before) in canvas.pixels_mut().iter_mut().zip(before.pixels()) {
                *pixel = *pixel & !kept | before & kept;
            }
        }
    }

    /// 切り抜いて重ねるもの。
    fn render_clipped(&mut self, clipped: &[usize], group: &mut Bitmap, clip: &[u8]) {
        for &index in clipped.iter() {
            let layer = self.layer(index);
            if !self.is_visible(index) {
                continue;
            }
            match layer.kind {
                LayerKind::Adjust => {
                    if !self.skips_adjustment(index) {
                        self.adjust(layer, group, Some(clip));
                    }
                }
                LayerKind::Folder => {
                    let content = self.folder_content(index);
                    Paint::new(folder_mode(layer), opacity(layer)).draw(group, &content, (0, 0), Some(clip));
                }
                _ => {
                    let Some(surface) = self.surface(layer) else {
                        continue;
                    };
                    let paint = Paint::new(Mode::from_key(&layer.blend), unit_opacity(layer));
                    let target = Target {
                        image: group,
                        place: (0, 0),
                        clip: Some(clip),
                    };
                    self.draw_surface(index, &surface, target, paint.with_fill(unit_fill(layer)));
                }
            }
        }
    }

    /// マスクを掛けた、フォルダーの中身。
    fn folder_content(&mut self, folder: usize) -> Bitmap {
        let mut content = self.render_isolated(folder);
        if let Some(mask) = self.whole_mask(self.layer(folder)) {
            apply_mask(&mut content, &mask);
        }
        content
    }

    fn render_folder(&mut self, folder: usize, canvas: &mut Bitmap) {
        let layer = self.layer(folder);
        if let Some((area, background)) = artboard(layer) {
            let mut content = self.canvas();
            let area = area.intersect(&content.bounds());
            content.fill(area, background);
            self.render_children(Some(folder), &mut content, false);
            let paint = Paint::new(Mode::Normal, unit_opacity(layer));
            paint.draw(canvas, &content.crop(area), (area.left, area.top), None);
            return;
        }
        let mode = folder_mode(layer);
        if self.use_effects(folder).is_some() {
            let image = self.folder_content(folder);
            if knockout(layer) != 0 {
                self.knock_out(canvas, &alphas(&image), layer);
            }
            let content = Surface {
                image,
                place: (0, 0),
                shape: None,
            };
            let paint = Paint::new(mode, unit_opacity(layer)).with_fill(unit_fill(layer));
            self.draw_surface(folder, &content, Target::whole(canvas), paint);
            return;
        }
        if knockout(layer) != 0 {
            let content = self.folder_content(folder);
            self.knock_out(canvas, &alphas(&content), layer);
            Paint::new(mode, opacity(layer)).draw(canvas, &content, (0, 0), None);
            return;
        }
        let mask = self.whole_mask(layer);
        if is_pass_through(layer) && layer.fill_opacity == 255 {
            if layer.opacity < 255 || mask.is_some() {
                let mut after = canvas.clone();
                self.render_children(Some(folder), &mut after, true);
                approach(canvas, &after, unit_opacity(layer), mask.as_deref());
            } else if self.cache.is_some() && self.is_isolatable(folder) {
                let content = self.render_isolated(folder);
                Paint::new(Mode::Normal, 1.0).draw(canvas, &content, (0, 0), None);
            } else {
                self.render_children(Some(folder), canvas, true);
            }
            return;
        }
        let content = self.render_isolated(folder);
        Paint::new(mode, opacity(layer)).draw(canvas, &content, (0, 0), mask.as_deref());
    }

    /// ほかのレイヤーを切り抜く元になっているフォルダー。
    fn render_clipping_folder(&mut self, unit: &Unit, canvas: &mut Bitmap) {
        let layer = self.layer(unit.base);
        let mut group = self.folder_content(unit.base);
        let clip = alphas(&group);
        if !is_pass_through(layer) || layer.fill_opacity < 255 {
            self.render_clipped(&unit.clipped, &mut group, &clip);
            Paint::new(folder_mode(layer), opacity(layer)).draw(canvas, &group, (0, 0), None);
            return;
        }
        // 下と混ざった結果に、切り抜いたものによる違いだけを足す。
        let normal = Paint::new(Mode::Normal, 1.0);
        let (mut plain, mut mixed, mut after) = (canvas.clone(), canvas.clone(), canvas.clone());
        self.render_folder(unit.base, &mut after);
        approach(canvas, &after, 1.0, Some(&covered(&clip)));
        normal.draw(&mut plain, &group, (0, 0), None);
        self.render_clipped(&unit.clipped, &mut group, &clip);
        normal.draw(&mut mixed, &group, (0, 0), None);
        for ((pixel, mixed), plain) in canvas
            .pixels_mut()
            .iter_mut()
            .zip(mixed.pixels())
            .zip(plain.pixels())
        {
            if mixed == plain {
                continue;
            }
            let [(color, alpha), (added, more), (removed, less)] = [*pixel, *mixed, *plain].map(unpack);
            let total = (alpha + more - less).clamp(0.0, 1.0);
            let sum = |index: usize| color[index] * alpha + added[index] * more - removed[index] * less;
            *pixel = blend::pack(
                std::array::from_fn(|index| if total > 0.0 { sum(index) / total } else { 0.0 }),
                total,
            );
        }
    }

    /// `shape` のところを、下にあるものが見えない状態に戻す。
    fn knock_out(&mut self, canvas: &mut Bitmap, shape: &[u8], layer: &Layer) {
        let target = match self.scopes.last() {
            Some(scope) if knockout(layer) == 1 => scope.clone(),
            _ if self.scopes.iter().any(Option::is_none) => None,
            _ => Some(self.background_layer()),
        };
        let target = target.unwrap_or_else(|| self.canvas());
        let opacity = unit_opacity(layer);
        let mask: Vec<u8> = shape
            .iter()
            .map(|value| (f32::from(*value) * opacity + 0.5) as u8)
            .collect();
        approach(canvas, &target, 1.0, Some(&mask));
    }

    /// 背景レイヤーだけの画像。
    fn background_layer(&mut self) -> Bitmap {
        if let Some(background) = &self.background {
            return background.clone();
        }
        let mut canvas = self.canvas();
        let first = self.psd.layers.first().filter(|_| !self.psd.has_merged_alpha);
        if let Some(layer) = first
            && layer.kind == LayerKind::Normal
            && layer.parent.is_none()
            && self.is_visible(0)
            && let Some(surface) = self.surface(layer)
        {
            Paint::new(Mode::Normal, 1.0).draw(&mut canvas, &surface.image, surface.place, None);
        }
        self.background = Some(canvas.clone());
        canvas
    }

    /// 1 枚だけを描いたものと、その場所。
    fn render_single(&mut self, index: usize) -> Option<(Bitmap, (i32, i32))> {
        let layer = self.layer(index);
        match layer.kind {
            LayerKind::Hidden | LayerKind::Adjust => None,
            LayerKind::Folder => {
                let mut canvas = self.canvas();
                self.render_folder(index, &mut canvas);
                let area = content_area(&canvas);
                (!area.is_empty()).then(|| (canvas.crop(area), (area.left, area.top)))
            }
            _ => {
                let surface = self.surface(layer)?;
                let margin = self.active_effects(index).map_or(0, |effects| effects.margin());
                let place = (surface.place.0 - margin, surface.place.1 - margin);
                let (width, height) = (
                    surface.image.width() + 2 * margin,
                    surface.image.height() + 2 * margin,
                );
                if i64::from(width) * i64::from(height) > MAX_PIXELS {
                    return None;
                }
                let mut canvas = Bitmap::new(width, height, 0);
                let target = Target {
                    image: &mut canvas,
                    place,
                    clip: None,
                };
                let paint = Paint::new(Mode::Normal, unit_opacity(layer)).with_fill(unit_fill(layer));
                self.draw_surface(index, &surface, target, paint);
                Some((canvas, place))
            }
        }
    }

    /// 重ねる前の画像の、ある点の不透明度。
    fn alpha_at(&mut self, index: usize, (x, y): (i32, i32)) -> u32 {
        let layer = self.layer(index);
        let is_whole = layer.kind == LayerKind::Fill || layer.area.is_empty();
        if !is_whole && !layer.area.contains(x, y) {
            return 0;
        }
        let signature = self
            .cache
            .is_some()
            .then(|| self.signature(index..index + 1, false));
        if let (Some(cache), Some(signature)) = (&mut self.cache, &signature)
            && let Some(entry) = cache.find(Kind::Surface, index, signature)
        {
            let pixel = entry.image.get(x - entry.place.0, y - entry.place.1);
            return pixel.unwrap_or(0) >> 24;
        }
        let (image, place) = match self.surface(layer) {
            Some(surface) => (surface.image, surface.place),
            None => (Bitmap::new(0, 0, 0), (0, 0)),
        };
        let alpha = image.get(x - place.0, y - place.1).unwrap_or(0) >> 24;
        if let (Some(cache), Some(signature)) = (&mut self.cache, signature) {
            cache.keep(
                Kind::Surface,
                index,
                Entry::new(signature, place, image, Stats::default()),
            );
        }
        alpha
    }

    /// 切り抜く元になっているレイヤー。
    fn base_of(&self, index: usize) -> Option<usize> {
        let units = self.units(self.layer(index).parent);
        let unit = units.into_iter().find(|unit| unit.clipped.contains(&index))?;
        (!self.layer(unit.base).is_clipped).then_some(unit.base)
    }

    fn hit(&mut self, point: (i32, i32), least: u32) -> Option<usize> {
        let bounds = self.psd.bounds();
        if !bounds.contains(point.0, point.1) {
            return None;
        }
        let spot = point.1 as usize * bounds.width() as usize + point.0 as usize;
        let mut masks: HashMap<usize, u32> = HashMap::new();
        (0..self.psd.layers.len()).rev().find(|&index| {
            let layer = self.layer(index);
            let is_drawn = !matches!(
                layer.kind,
                LayerKind::Folder | LayerKind::Hidden | LayerKind::Adjust
            );
            if !is_drawn || !self.is_shown(index) {
                return false;
            }
            let fade = |alpha: u32, layer: &Layer| {
                alpha * u32::from(layer.opacity) / 255 * u32::from(layer.fill_opacity) / 255
            };
            let mut alpha = fade(self.alpha_at(index, point), layer);
            let mut parent = layer.parent;
            while let Some(folder) = parent.filter(|_| alpha > 0) {
                let group = self.layer(folder);
                let mask = masks
                    .entry(folder)
                    .or_insert_with(|| self.whole_mask(group).map_or(255, |mask| mask[spot].into()));
                alpha = fade(alpha, group) * *mask / 255;
                parent = group.parent;
            }
            if alpha < least {
                return false;
            }
            if !layer.is_clipped {
                return true;
            }
            self.base_of(index).is_some_and(|base| {
                let is_picture = !matches!(self.layer(base).kind, LayerKind::Folder | LayerKind::Adjust);
                self.is_visible(base) && (!is_picture || self.alpha_at(base, point) > 0)
            })
        })
    }
}

fn unit_opacity(layer: &Layer) -> f32 {
    unit(layer.opacity)
}

fn unit_fill(layer: &Layer) -> f32 {
    unit(layer.fill_opacity)
}

/// 通過は、別に描いてから重ねるときには通常と同じになる。
fn folder_mode(layer: &Layer) -> Mode {
    Mode::from_key(&layer.blend)
}

impl<'a> Target<'a> {
    fn whole(image: &'a mut Bitmap) -> Self {
        Self {
            image,
            place: (0, 0),
            clip: None,
        }
    }
}

impl Psd {
    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    fn is_drawable(&self) -> bool {
        !self.bounds().is_empty() && i64::from(self.width) * i64::from(self.height) <= MAX_PIXELS
    }

    /// すべてのレイヤーを重ねた画像。大きすぎれば `None`。
    pub fn composite(&self, options: &Options, cache: Option<&mut Cache>) -> Option<(Bitmap, Stats)> {
        if !self.is_drawable() {
            return None;
        }
        let background = options.background.map_or(0, |[red, green, blue]| {
            u32::from_be_bytes([255, red, green, blue])
        });
        let mut canvas = Bitmap::new(self.width, self.height, background);
        let mut compositor = Compositor::new(self, options, cache);
        compositor.render_all(&mut canvas);
        Some((canvas, compositor.stats))
    }

    /// 1 枚のレイヤーを、効果も付けて描いた画像と、その左上の座標。
    pub fn render_layer(&self, index: usize, options: &Options) -> Option<(Bitmap, (i32, i32))> {
        if index >= self.layers.len() || !self.is_drawable() {
            return None;
        }
        Compositor::new(self, options, None).render_single(index)
    }

    /// ある点に見えている、いちばん上のレイヤー。`least` より薄いものは飛ばす。
    pub fn layer_at(
        &self,
        point: (i32, i32),
        options: &Options,
        cache: &mut Cache,
        least: u8,
    ) -> Option<usize> {
        if !self.is_drawable() {
            return None;
        }
        Compositor::new(self, options, Some(cache)).hit(point, least.max(1).into())
    }
}

#[cfg(test)]
mod tests;
