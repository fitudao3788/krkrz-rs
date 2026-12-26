//! レイヤーの効果。影や縁取りなどを付けて重ねる。

use rayon::prelude::*;

use super::{
    adjust::curve,
    blend::{Mode, Paint, pack, to_byte, unpack},
    color::read_color,
    gradient::{GradientFill, table_index},
    pattern::PatternFill,
    plane::{Plane, box_radii},
};
use crate::{
    Bitmap, Rect,
    psd::{Descriptor, Item, Layer, Psd},
};

/// 塗るもの。
#[derive(Clone)]
pub enum Source {
    Solid([u8; 3]),
    Gradient(GradientFill),
    Pattern(PatternFill),
}

#[derive(Clone)]
struct Shadow {
    paint: Paint,
    color: [u8; 3],
    angle: f64,
    distance: f64,
    size: f64,
    spread: f64,
    /// レイヤーの下には影を描かないか。
    is_hidden_below: bool,
    contour: Option<[u8; 256]>,
}

#[derive(Clone)]
struct Glow {
    paint: Paint,
    source: Source,
    size: f64,
    spread: f64,
    is_precise: bool,
    range: f64,
    is_from_center: bool,
    contour: Option<[u8; 256]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Position {
    Outside,
    Inside,
    Center,
}

#[derive(Clone)]
struct Stroke {
    paint: Paint,
    source: Source,
    size: f64,
    position: Position,
}

#[derive(Clone)]
struct Overlay {
    paint: Paint,
    source: Source,
}

#[derive(Clone)]
struct Satin {
    paint: Paint,
    color: [u8; 3],
    angle: f64,
    distance: f64,
    size: f64,
    is_inverted: bool,
    contour: Option<[u8; 256]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BevelStyle {
    Outer,
    Inner,
    Emboss,
    Pillow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Technique {
    Smooth,
    ChiselHard,
    ChiselSoft,
}

#[derive(Clone)]
struct Bevel {
    style: BevelStyle,
    technique: Technique,
    is_up: bool,
    depth: f64,
    size: f64,
    soften: f64,
    angle: f64,
    altitude: f64,
    highlight: (Paint, [u8; 3]),
    shade: (Paint, [u8; 3]),
}

/// 同じ種類の効果は、上にあるものから順に並ぶ。
#[derive(Clone, Default)]
pub struct Effects {
    drop_shadows: Vec<Shadow>,
    inner_shadows: Vec<Shadow>,
    outer_glow: Option<Glow>,
    inner_glow: Option<Glow>,
    strokes: Vec<Stroke>,
    color_overlays: Vec<Overlay>,
    gradient_overlays: Vec<Overlay>,
    pattern_overlay: Option<Overlay>,
    satin: Option<Satin>,
    bevel: Option<Bevel>,
    /// 塗りの不透明度を、内側の効果にも掛けるか。
    blends_interior: bool,
    /// レイヤーに合わせた模様の始まり。
    reference: Option<(f64, f64)>,
    /// 読み取れなかった塗りの数。
    pub unsupported: usize,
}

fn is_enabled(info: &&Descriptor) -> bool {
    info.flag("enab").unwrap_or(true)
}

/// 使う設定になっている効果。複数あるときの一覧を優先する。
fn enabled<'a>(info: &'a Descriptor, name: &str, list: &str) -> Vec<&'a Descriptor> {
    let items = info.list(list).iter().filter_map(Item::descriptor);
    let items: Vec<&Descriptor> = items.filter(is_enabled).collect();
    if items.is_empty() {
        info.child(name).into_iter().filter(is_enabled).collect()
    } else {
        items
    }
}

fn paint(info: &Descriptor, mode: &str, opacity: &str, default: f64) -> Paint {
    let opacity = info.number(opacity).unwrap_or(default) / 100.0;
    Paint::new(Mode::from_name(info.choice(mode)), opacity as f32)
}

/// 濃さの変わり方を表す曲線。まっすぐなら `None`。
fn contour(info: &Descriptor, name: &str) -> Option<[u8; 256]> {
    let points = info.child(name)?.list("Crv ").iter().filter_map(Item::descriptor);
    let points: Vec<(f64, f64)> = points
        .map(|point| {
            (
                point.number("Hrzn").unwrap_or(0.0),
                point.number("Vrtc").unwrap_or(0.0),
            )
        })
        .collect();
    let table = curve(&points);
    let is_straight = (0..).zip(table).all(|(index, value)| index == u32::from(value));
    (points.len() > 1 && !is_straight).then_some(table)
}

/// 効果全体で使う設定。
struct Reader<'a> {
    psd: &'a Psd,
    angle: f64,
    altitude: f64,
    unsupported: usize,
}

impl Reader<'_> {
    fn source(&mut self, info: &Descriptor, kind: Option<&str>) -> Option<Source> {
        let kind = kind.map(|kind| info.choice(kind)).unwrap_or_default();
        let has = |name| kind.is_empty() && info.get(name).is_some();
        if kind == b"GrFl" || has("Grad") {
            let gradient = GradientFill::read(info, 90.0);
            self.unsupported += usize::from(gradient.is_none());
            return gradient.map(Source::Gradient);
        }
        if kind == b"Ptrn" || has("Ptrn") && !has("Clr ") {
            return PatternFill::read(self.psd, info).map(Source::Pattern);
        }
        Some(Source::Solid(read_color(info.child("Clr "))))
    }

    fn angle(&self, info: &Descriptor) -> f64 {
        if info.flag("uglg").unwrap_or(true) {
            self.angle
        } else {
            info.number("lagl").unwrap_or(120.0)
        }
    }

    fn shadow(&self, info: &Descriptor) -> Shadow {
        let number = |name| info.number(name).unwrap_or(5.0);
        Shadow {
            paint: paint(info, "Md  ", "Opct", 75.0),
            color: read_color(info.child("Clr ")),
            angle: self.angle(info),
            distance: number("Dstn"),
            size: number("blur"),
            spread: spread(info),
            is_hidden_below: info.flag("layerConceals").unwrap_or(true),
            contour: contour(info, "TrnS"),
        }
    }

    fn glow(&mut self, info: &Descriptor) -> Glow {
        Glow {
            paint: paint(info, "Md  ", "Opct", 75.0),
            source: self.source(info, None).unwrap_or(Source::Solid([0; 3])),
            size: info.number("blur").unwrap_or(5.0),
            spread: spread(info),
            is_precise: info.choice("GlwT") == b"PrBL",
            range: info.number("Inpr").unwrap_or(50.0) / 100.0,
            is_from_center: info.choice("glwS") == b"SrcC",
            contour: contour(info, "TrnS"),
        }
    }

    fn stroke(&mut self, info: &Descriptor) -> Stroke {
        Stroke {
            paint: paint(info, "Md  ", "Opct", 100.0),
            source: self.source(info, Some("PntT")).unwrap_or(Source::Solid([0; 3])),
            size: info.number("Sz  ").unwrap_or(3.0),
            position: match info.choice("Styl") {
                b"InsF" => Position::Inside,
                b"CtrF" => Position::Center,
                _ => Position::Outside,
            },
        }
    }

    fn overlays(&mut self, infos: &[&Descriptor]) -> Vec<Overlay> {
        let overlays = infos.iter().filter_map(|info| {
            Some(Overlay {
                paint: paint(info, "Md  ", "Opct", 100.0),
                source: self.source(info, None)?,
            })
        });
        overlays.collect()
    }

    fn bevel(&self, info: &Descriptor) -> Bevel {
        let number = |name, default| info.number(name).unwrap_or(default);
        let side = |mode, opacity, color| (paint(info, mode, opacity, 75.0), read_color(info.child(color)));
        Bevel {
            style: match info.choice("bvlS") {
                b"OtrB" => BevelStyle::Outer,
                b"Embs" => BevelStyle::Emboss,
                b"PlEb" => BevelStyle::Pillow,
                _ => BevelStyle::Inner,
            },
            technique: match info.choice("bvlT") {
                b"PrBL" => Technique::ChiselHard,
                b"Slmt" => Technique::ChiselSoft,
                _ => Technique::Smooth,
            },
            is_up: info.choice("bvlD") != b"Out ",
            depth: number("srgR", 100.0) / 100.0,
            size: number("blur", 5.0),
            soften: number("Sftn", 0.0),
            angle: self.angle(info),
            altitude: if info.flag("uglg").unwrap_or(true) {
                self.altitude
            } else {
                number("Lald", 30.0)
            },
            highlight: side("hglM", "hglO", "hglC"),
            shade: side("sdwM", "sdwO", "sdwC"),
        }
    }
}

fn spread(info: &Descriptor) -> f64 {
    (info.number("Ckmt").unwrap_or(0.0) / 100.0).clamp(0.0, 1.0)
}

fn satin(info: &Descriptor) -> Satin {
    let number = |name, default| info.number(name).unwrap_or(default);
    Satin {
        paint: paint(info, "Md  ", "Opct", 50.0),
        color: read_color(info.child("Clr ")),
        angle: number("lagl", 19.0),
        distance: number("Dstn", 11.0),
        size: number("blur", 14.0),
        is_inverted: info.flag("Invr").unwrap_or(true),
        contour: contour(info, "MpgS"),
    }
}

/// 模様の始まりを変えてあれば、その場所。
fn reference(layer: &Layer) -> Option<(f64, f64)> {
    let content = &layer.block(b"fxrp")?.content;
    let number = |start: usize| {
        let bytes = content.get(start..)?.first_chunk()?;
        Some(f64::from_be_bytes(*bytes)).filter(|value| value.is_finite())
    };
    number(0).zip(number(8))
}

impl Effects {
    /// 使っている効果がなければ `None`。
    pub fn read(psd: &Psd, layer: &Layer) -> Option<Self> {
        let info = [b"lfx2", b"lmfx", b"lfxs"]
            .into_iter()
            .find_map(|key| layer.descriptor(key, 8))?;
        if !info.flag("masterFXSwitch").unwrap_or(true) {
            return None;
        }
        let shared = |id| {
            let value = psd.resource(id).and_then(|content| content.first_chunk());
            value.map_or(30.0, |bytes| i32::from_be_bytes(*bytes).into())
        };
        let mut reader = Reader {
            psd,
            angle: shared(1037),
            altitude: shared(1049),
            unsupported: 0,
        };
        let all = |name, list| enabled(&info, name, list);
        let one = |name| info.child(name).filter(is_enabled);
        let effects = Self {
            drop_shadows: all("DrSh", "dropShadowMulti")
                .into_iter()
                .map(|info| reader.shadow(info))
                .collect(),
            inner_shadows: all("IrSh", "innerShadowMulti")
                .into_iter()
                .map(|info| reader.shadow(info))
                .collect(),
            outer_glow: one("OrGl").map(|info| reader.glow(info)),
            inner_glow: one("IrGl").map(|info| reader.glow(info)),
            strokes: all("FrFX", "frameFXMulti")
                .into_iter()
                .map(|info| reader.stroke(info))
                .collect(),
            color_overlays: reader.overlays(&all("SoFi", "solidFillMulti")),
            gradient_overlays: reader.overlays(&all("GrFl", "gradientFillMulti")),
            pattern_overlay: reader.overlays(one("patternFill").as_slice()).pop(),
            satin: one("ChFX").map(satin),
            bevel: one("ebbl").map(|info| reader.bevel(info)),
            blends_interior: layer
                .block(b"infx")
                .and_then(|block| block.content.first())
                .is_some_and(|flag| *flag != 0),
            reference: reference(layer),
            unsupported: reader.unsupported,
        };
        let is_used = !(effects.drop_shadows.is_empty()
            && effects.inner_shadows.is_empty()
            && effects.strokes.is_empty()
            && effects.color_overlays.is_empty()
            && effects.gradient_overlays.is_empty())
            || effects.outer_glow.is_some()
            || effects.inner_glow.is_some()
            || effects.pattern_overlay.is_some()
            || effects.satin.is_some()
            || effects.bevel.is_some();
        is_used.then_some(effects)
    }

    /// レイヤーの外にはみ出す幅。
    pub fn margin(&self) -> i32 {
        let shadows = self.drop_shadows.iter().chain(&self.inner_shadows);
        let glows = self.outer_glow.iter().chain(&self.inner_glow);
        let strokes = self
            .strokes
            .iter()
            .filter(|stroke| stroke.position != Position::Inside);
        let reaches = shadows
            .map(|shadow| shadow.distance + shadow.size * 1.5)
            .chain(glows.map(|glow| glow.size * 1.5))
            .chain(strokes.map(|stroke| stroke.size))
            .chain(self.bevel.iter().map(|bevel| bevel.size * 1.5))
            .chain(self.satin.iter().map(|satin| satin.distance + satin.size * 1.5));
        reaches.fold(0.0, f64::max).ceil() as i32 + 2
    }
}

/// 効果を付けて重ねるレイヤー。
pub struct Subject<'a> {
    pub image: &'a Bitmap,
    pub place: (i32, i32),
    /// 効果の元になる形。画像の不透明度と違うときにある。
    pub shape: Option<&'a [u8]>,
    /// 塗りの効果の上に重ねる、シェイプの線。
    pub line: Option<&'a Bitmap>,
    /// 文書の範囲の、左、上、右、下。
    pub document: [f64; 4],
}

/// 描いている途中の状態。
struct Work<'a> {
    effects: &'a Effects,
    area: Rect,
    margin: i32,
    document: [f64; 4],
    /// レイヤーの形が覆う割合。
    cover: Plane,
    /// 形が占める範囲。
    frame: [f64; 4],
    /// 効果を重ねていく、レイヤーの中身。
    content: Bitmap,
}

fn apply_contour(plane: &mut Plane, contour: Option<&[u8; 256]>) {
    let Some(contour) = contour else {
        return;
    };
    *plane = plane.map(|_, value| {
        let place = value.clamp(0.0, 1.0) * 255.0;
        let index = (place as usize).min(254);
        let (from, to) = (f32::from(contour[index]), f32::from(contour[index + 1]));
        (from + (to - from) * (place - index as f32)) / 255.0
    });
}

fn solid([red, green, blue]: [u8; 3]) -> u32 {
    u32::from_be_bytes([255, red, green, blue])
}

/// `colors` を、`cover` の割合で重ねる。
fn draw(dest: &mut Bitmap, colors: &Bitmap, cover: &Plane, place: (i32, i32), paint: Paint) {
    let neutral = paint.mode.neutral();
    let mut colors = colors.clone();
    let bounds = colors.bounds();
    colors.for_each_row(bounds, |y, row| {
        for (pixel, cover) in row.iter_mut().zip(&cover.values[y as usize * cover.width..]) {
            let (color, alpha) = unpack(*pixel);
            *pixel = match neutral {
                Some(neutral) => {
                    let part = alpha * cover * paint.opacity.clamp(0.0, 1.0);
                    let color = color.map(|value| neutral + (value - neutral) * part);
                    pack(color, if part > 0.0 { 1.0 } else { 0.0 })
                }
                None => pack(color, alpha * cover),
            };
        }
    });
    let opacity = if neutral.is_some() { 1.0 } else { paint.opacity };
    Paint { opacity, ..paint }.draw(dest, &colors, place, None);
}

fn fade(paint: Paint, opacity: f32) -> Paint {
    Paint {
        opacity: paint.opacity * opacity,
        ..paint
    }
}

impl Work<'_> {
    fn colors(&self, color: [u8; 3]) -> Bitmap {
        Bitmap::new(self.area.width(), self.area.height(), solid(color))
    }

    fn paint_source(&self, source: &Source, frame: [f64; 4]) -> Bitmap {
        match source {
            Source::Solid(color) => self.colors(*color),
            Source::Gradient(gradient) => {
                gradient.draw(self.area, if gradient.is_aligned { frame } else { self.document })
            }
            Source::Pattern(pattern) => {
                let origin = match self.effects.reference {
                    Some((x, y)) if pattern.is_aligned => (self.document[0] + x, self.document[1] + y),
                    _ if pattern.is_aligned => (frame[0], frame[1]),
                    _ => (self.document[0], self.document[1]),
                };
                pattern.draw(
                    self.area,
                    (origin.0 + pattern.phase.0, origin.1 + pattern.phase.1),
                )
            }
        }
    }

    /// 外側は隠す。
    fn outside(&self, plane: &Plane) -> Plane {
        plane.map(|index, value| value * (1.0 - self.cover.values[index]))
    }

    fn drop_shadow(&self, dest: &mut Bitmap, shadow: &Shadow, opacity: f32) {
        let (sin, cos) = shadow.angle.to_radians().sin_cos();
        let moved = self
            .cover
            .shifted(-cos * shadow.distance, sin * shadow.distance, 0.0);
        let mut cover = moved.spread(shadow.spread, shadow.size, 0.0);
        apply_contour(&mut cover, shadow.contour.as_ref());
        if shadow.is_hidden_below {
            cover = self.outside(&cover);
        }
        let place = (self.area.left, self.area.top);
        draw(
            dest,
            &self.colors(shadow.color),
            &cover,
            place,
            fade(shadow.paint, opacity),
        );
    }

    fn inner_shadow(&mut self, shadow: &Shadow) {
        let (sin, cos) = shadow.angle.to_radians().sin_cos();
        let moved = self
            .cover
            .inverted()
            .shifted(-cos * shadow.distance, sin * shadow.distance, 1.0);
        let mut cover = moved.spread(shadow.spread, shadow.size, 1.0);
        apply_contour(&mut cover, shadow.contour.as_ref());
        let colors = self.colors(shadow.color);
        draw(&mut self.content, &colors, &cover, (0, 0), shadow.paint);
    }

    /// 光の濃さ。範囲で調整する前のものも返す。`base` は光の元。
    fn glow_cover(&self, glow: &Glow, base: &Plane, is_inner: bool) -> (Plane, Plane) {
        let (raw, scale) = if glow.is_precise {
            let solid = glow.spread * glow.size;
            let rest = glow.size - solid;
            let distance = self.cover.distance(!is_inner, 0.5);
            let raw = base.map(|index, value| {
                let away = (f64::from(distance.values[index]) - solid).max(0.0);
                value.max(((rest + 1.0 - away) / (rest + 1.0)).clamp(0.0, 1.0) as f32)
            });
            (raw, if glow.range > 0.0 { 0.5 / glow.range } else { 1.0 })
        } else {
            let raw = base.spread(glow.spread, glow.size, if is_inner { 1.0 } else { 0.0 });
            let is_narrowed = glow.range > 0.0 && glow.range < 1.0;
            (raw, if is_narrowed { 1.0 / glow.range } else { 1.0 })
        };
        let mut cover = raw.map(|_, value| ((f64::from(value) * scale) as f32).clamp(0.0, 1.0));
        apply_contour(&mut cover, glow.contour.as_ref());
        (cover, raw)
    }

    fn glow_colors(&self, glow: &Glow, cover: &Plane, is_inner: bool) -> Bitmap {
        let gradient = match &glow.source {
            Source::Gradient(gradient) => gradient,
            Source::Solid(color) => return self.colors(*color),
            Source::Pattern(_) => return self.colors([0; 3]),
        };
        let table = gradient.gradient.table();
        let colors = cover.values.par_iter().with_min_len(4096).map(|value| {
            let is_reversed = is_inner == gradient.is_reversed;
            table[table_index(f64::from(if is_reversed { 1.0 - value } else { *value }))]
        });
        Bitmap::from_pixels(self.area.width(), self.area.height(), colors.collect())
    }

    fn outer_glow(&self, dest: &mut Bitmap, glow: &Glow, opacity: f32) {
        let (mut cover, raw) = self.glow_cover(glow, &self.cover, false);
        let colors = self.glow_colors(glow, &cover, false);
        if matches!(glow.source, Source::Gradient(_)) {
            // 濃さはグラデーションの色で表し、光の端だけを薄くする。
            cover = raw.map(|_, value| (value * 8.33).min(1.0));
        }
        let place = (self.area.left, self.area.top);
        draw(
            dest,
            &colors,
            &self.outside(&cover),
            place,
            fade(glow.paint, opacity),
        );
    }

    fn inner_glow(&mut self, glow: &Glow) {
        let (mut cover, _) = self.glow_cover(glow, &self.cover.inverted(), true);
        if glow.is_from_center {
            cover = cover.inverted();
        }
        let colors = self.glow_colors(glow, &cover, true);
        draw(&mut self.content, &colors, &cover, (0, 0), glow.paint);
    }

    fn overlay(&mut self, overlay: &Overlay) {
        let colors = self.paint_source(&overlay.source, self.frame);
        let inside = self.cover.map(|_, value| if value > 0.0 { 1.0 } else { 0.0 });
        draw(&mut self.content, &colors, &inside, (0, 0), overlay.paint);
    }

    fn satin(&mut self, satin: &Satin) {
        /// 大きさに対する、ぼかす幅。
        const BLUR: f64 = 0.42;
        let (sin, cos) = satin.angle.to_radians().sin_cos();
        let (x, y) = ((cos * satin.distance).round(), (-sin * satin.distance).round());
        let [one, other] = [(x, y), (-x, -y)].map(|(x, y)| {
            let mut plane = self.cover.shifted(x, y, 0.0);
            blur(&mut plane, satin.size * BLUR);
            apply_contour(&mut plane, satin.contour.as_ref());
            plane
        });
        let cover = one.map(|index, value| {
            let difference = (value - other.values[index]).abs();
            if satin.is_inverted {
                1.0 - difference
            } else {
                difference
            }
        });
        let colors = self.colors(satin.color);
        draw(&mut self.content, &colors, &cover, (0, 0), satin.paint);
    }

    /// シェイプの線を、塗りの効果の上に重ねる。
    fn draw_line(&mut self, line: &Bitmap, fill: f32) {
        let area = line.bounds().offset(self.margin, self.margin);
        let (margin, cover) = (self.margin, &self.cover);
        self.content.for_each_row(area, |y, row| {
            let covers = &cover.values[y as usize * cover.width + margin as usize..];
            for ((pixel, above), cover) in row.iter_mut().zip(line.row(y - margin)).zip(covers) {
                let (color, alpha) = unpack(*above);
                if *cover <= 0.0 || alpha <= 0.0 {
                    continue;
                }
                let part = (alpha / cover).min(1.0) * fill;
                let (ground, base) = unpack(*pixel);
                let total = part + base * (1.0 - part);
                let mix = |index: usize| color[index] * part + ground[index] * base * (1.0 - part);
                *pixel = pack(
                    std::array::from_fn(|index| if total > 0.0 { mix(index) / total } else { 0.0 }),
                    total,
                );
            }
        });
    }

    /// 斜面の、明るいところと暗いところ。
    fn bevel_sides(&self, bevel: &Bevel) -> [Plane; 2] {
        let has_both = matches!(bevel.style, BevelStyle::Emboss | BevelStyle::Pillow);
        let is_smooth = bevel.technique == Technique::Smooth;
        let width = if has_both { bevel.size / 2.0 } else { bevel.size };
        let height = if is_smooth {
            let mut height = self.cover.clone();
            blur(&mut height, width * BEVEL_BLUR);
            height
        } else {
            let (outward, inward) = (self.cover.distance(false, 0.5), self.cover.distance(true, 0.5));
            let mut height = self.cover.map(|index, value| {
                let away = if value >= 0.5 {
                    f64::from(outward.values[index]) - 0.5
                } else {
                    0.5 - f64::from(inward.values[index])
                };
                let height = match bevel.style {
                    BevelStyle::Outer => 1.0 + away / width,
                    BevelStyle::Inner => away / width,
                    _ => 0.5 + away / (2.0 * width),
                };
                height.clamp(0.0, 1.0) as f32
            });
            if bevel.technique == Technique::ChiselSoft {
                blur(&mut height, 1.0);
            }
            height
        };
        let (angle, altitude) = (bevel.angle.to_radians(), bevel.altitude.to_radians());
        let light = (
            altitude.cos() * angle.cos(),
            -altitude.cos() * angle.sin(),
            altitude.sin(),
        );
        let steepness =
            bevel.depth * if is_smooth { width } else { width * 0.46 } * if bevel.is_up { 0.5 } else { -0.5 };
        let shade = self.cover.map(|index, cover| {
            let (x, y) = ((index % height.width) as isize, (index / height.width) as isize);
            let turn = if bevel.style == BevelStyle::Pillow && cover < 0.5 {
                -steepness
            } else {
                steepness
            };
            let across = f64::from(height.at(x + 1, y) - height.at(x - 1, y)) * turn;
            let down = f64::from(height.at(x, y + 1) - height.at(x, y - 1)) * turn;
            let length = (across * across + down * down + 1.0).sqrt();
            let shade = (light.2 - across * light.0 - down * light.1) / length - light.2;
            // 正なら明るく、負なら暗い。
            (if shade > 0.0 {
                shade / (1.0 - light.2 + 1e-6)
            } else {
                shade / (light.2 + 1e-6)
            }) as f32
        });
        [1.0, -1.0].map(|sign| {
            let mut side = shade.map(|_, value| (value * sign).clamp(0.0, 1.0));
            blur(&mut side, bevel.soften * BEVEL_BLUR);
            side
        })
    }

    fn stroke(&mut self, stroke: &Stroke) {
        let size = if stroke.position == Position::Center {
            stroke.size / 2.0
        } else {
            stroke.size
        };
        let cover = &self.cover;
        let reach = |is_outward: bool| {
            let distance = soft_distance(cover, is_outward);
            distance.map(|_, value| (size as f32 - value).clamp(0.0, 1.0))
        };
        let outer = (stroke.position != Position::Inside).then(|| reach(true));
        let inner = (stroke.position != Position::Outside)
            .then(|| reach(false).map(|index, value| if cover.values[index] > 0.0 { value } else { 0.0 }));
        let grown = if outer.is_some() {
            (size.ceil() - 1.0).max(0.0)
        } else {
            0.0
        };
        let [left, top, right, bottom] = self.frame;
        let colors = self.paint_source(
            &stroke.source,
            [left - grown, top - grown, right + grown, bottom + grown],
        );
        let part =
            |plane: &Option<Plane>, index: usize| plane.as_ref().map_or(0.0, |plane| plane.values[index]);
        if stroke.paint.mode != Mode::Normal {
            let cover = cover.map(|index, value| {
                let outer = part(&outer, index) * (1.0 - value);
                outer.max(value * part(&inner, index))
            });
            draw(&mut self.content, &colors, &cover, (0, 0), stroke.paint);
            return;
        }
        let opacity = stroke.paint.opacity.clamp(0.0, 1.0);
        let bounds = self.content.bounds();
        self.content.for_each_row(bounds, |y, row| {
            let start = y as usize * cover.width;
            for (index, (pixel, color)) in (start..).zip(row.iter_mut().zip(colors.row(y))) {
                let ((ground, mut alpha), (color, own)) = (unpack(*pixel), unpack(*color));
                let mut sum = ground.map(|value| value * alpha);
                let inside = cover.values[index];
                let within = if inside > 0.0 {
                    part(&inner, index) * opacity * own
                } else {
                    0.0
                };
                let beyond = part(&outer, index) * opacity * own * (1.0 - inside);
                for (sum, color) in sum.iter_mut().zip(color) {
                    *sum = *sum * (1.0 - within) + color * (within * inside + beyond);
                }
                alpha = (alpha * (1.0 - within) + within * inside + beyond).min(1.0);
                *pixel = pack(sum.map(|sum| if alpha > 0.0 { sum / alpha } else { 0.0 }), alpha);
            }
        });
    }
}

/// 斜面の幅に対する、ぼかす幅。
const BEVEL_BLUR: f64 = 0.4;

fn blur(plane: &mut Plane, sigma: f64) {
    if sigma > 0.25 {
        plane.blur(box_radii(sigma), Some(0.0));
    }
}

/// 半透明の画素を、その割合だけ中に入った端とみなした距離。
fn soft_distance(cover: &Plane, is_outward: bool) -> Plane {
    let levels = (1..16).map(|level| level as f32 / 16.0);
    let levels = std::iter::once(1.0 / 255.0).chain(levels).chain([254.5 / 255.0]);
    let mut nearest = cover.map(|_, _| 1e9);
    let mut last: Option<(f32, Plane)> = None;
    for level in levels {
        let threshold = if is_outward { level } else { 1.0 - level + 1e-6 };
        // 間の値の画素がなければ、前の結果と同じになる。
        let distance = match last.take() {
            Some((before, distance))
                if {
                    let range = threshold.min(before)..threshold.max(before);
                    !cover.values.par_iter().any(|value| range.contains(value))
                } =>
            {
                distance
            }
            _ => cover.distance(is_outward, threshold),
        };
        nearest = nearest.map(|index, value| value.min(distance.values[index] - level));
        last = Some((threshold, distance));
    }
    nearest
}

impl Effects {
    /// 効果を付けて `dest` に重ねる。
    pub fn draw(&self, dest: &mut Bitmap, subject: &Subject, paint: Paint) {
        /// これより大きなものには、効果を付けない。
        const MOST: i64 = 1 << 26;
        let (image, margin) = (subject.image, self.margin());
        let area = image.bounds().offset(subject.place.0, subject.place.1);
        let area = Rect {
            left: area.left - margin,
            top: area.top - margin,
            right: area.right + margin,
            bottom: area.bottom + margin,
        };
        if i64::from(area.width()) * i64::from(area.height()) > MOST {
            paint.draw(dest, image, subject.place, None);
            return;
        }
        let opacity = paint.opacity;
        let fill = paint.fill.clamp(0.0, 1.0);
        let (inner_fill, outer_fill) = if self.blends_interior {
            (1.0, fill)
        } else {
            (fill, 1.0)
        };
        let (width, line) = (area.width() as usize, image.width() as usize);
        let mut cover = Plane::new(width, area.height() as usize);
        let mut content = Bitmap::new(area.width(), area.height(), 0);
        let mut frame = Rect::default();
        for y in 0..image.height() {
            let start = (y + margin) as usize * width + margin as usize;
            let covers = &mut cover.values[start..][..line];
            let row = image.row(y);
            for (x, (cover, pixel)) in covers.iter_mut().zip(row).enumerate() {
                let shape = subject
                    .shape
                    .map_or((pixel >> 24) as u8, |shape| shape[y as usize * line + x]);
                *cover = f32::from(shape) / 255.0;
            }
            let is_covered = |cover: &f32| *cover > 0.0;
            if let (Some(first), Some(last)) = (
                covers.iter().position(is_covered),
                covers.iter().rposition(is_covered),
            ) {
                frame = frame.union(&Rect::new(first as i32, y, (last - first + 1) as i32, 1));
            }
            let pixels = &mut content.pixels_mut()[start..][..line];
            for ((pixel, source), cover) in pixels.iter_mut().zip(row).zip(covers) {
                let (_, alpha) = unpack(*source);
                let alpha = if *cover > 0.0 {
                    to_byte((alpha / *cover).min(1.0) * inner_fill)
                } else {
                    0
                };
                *pixel = source & 0xff_ffff | u32::from(alpha) << 24;
            }
        }
        if frame.is_empty() {
            frame = image.bounds();
        }
        let frame = frame.offset(subject.place.0, subject.place.1);
        let mut work = Work {
            effects: self,
            area,
            margin,
            document: subject.document,
            cover,
            frame: [frame.left, frame.top, frame.right, frame.bottom].map(f64::from),
            content,
        };
        for shadow in self.drop_shadows.iter().rev() {
            work.drop_shadow(dest, shadow, opacity);
        }
        if let Some(glow) = &self.outer_glow {
            work.outer_glow(dest, glow, opacity);
        }
        let overlays = self
            .gradient_overlays
            .iter()
            .rev()
            .chain(self.color_overlays.iter().rev());
        for overlay in self.pattern_overlay.iter().chain(overlays) {
            work.overlay(overlay);
        }
        if let Some(satin) = &self.satin {
            work.satin(satin);
        }
        if let Some(glow) = &self.inner_glow {
            work.inner_glow(glow);
        }
        for shadow in self.inner_shadows.iter().rev() {
            work.inner_shadow(shadow);
        }
        if let Some(line) = subject.line {
            work.draw_line(line, inner_fill);
        }
        let bevel = self.bevel.as_ref().filter(|bevel| bevel.size > 0.0);
        let bevel = bevel.map(|bevel| (bevel, work.bevel_sides(bevel)));
        // 暗いほうを先に描く。
        let sides = bevel.iter().flat_map(|(bevel, [highlight, shade])| {
            [(bevel, shade, &bevel.shade), (bevel, highlight, &bevel.highlight)]
        });
        for (bevel, side, (paint, color)) in sides.clone() {
            if bevel.style != BevelStyle::Outer {
                let inside = side.map(|index, value| {
                    if work.cover.values[index] > 0.0 {
                        value
                    } else {
                        0.0
                    }
                });
                let colors = work.colors(*color);
                draw(&mut work.content, &colors, &inside, (0, 0), *paint);
            }
        }
        let cover = &work.cover;
        let bounds = work.content.bounds();
        work.content.for_each_row(bounds, |y, row| {
            for (pixel, cover) in row.iter_mut().zip(&cover.values[y as usize * cover.width..]) {
                let alpha = to_byte((*pixel >> 24) as f32 / 255.0 * cover * outer_fill);
                *pixel = *pixel & 0xff_ffff | u32::from(alpha) << 24;
            }
        });
        for stroke in self.strokes.iter().rev().filter(|stroke| stroke.size > 0.0) {
            work.stroke(stroke);
        }
        let place = (area.left, area.top);
        paint.with_fill(1.0).draw(dest, &work.content, place, None);
        for (bevel, side, (paint, color)) in sides {
            if bevel.style != BevelStyle::Inner {
                draw(
                    dest,
                    &work.colors(*color),
                    &work.outside(side),
                    place,
                    fade(*paint, opacity),
                );
            }
        }
    }
}
