//! 図形の塗り方。

use std::sync::Arc;

use krkrz_graphics::Bitmap;
use krkrz_tjs2::{Error, Object, Result, Value};

use super::{hatch, member, number, numbers, points};
use crate::engine::engine;

type Point = [f32; 2];
/// 青、緑、赤、不透明度。
type Color = [f32; 4];

#[derive(Clone)]
pub enum Brush {
    Solid(u32),
    Hatch {
        style: i64,
        colors: [u32; 2],
    },
    Texture {
        image: Arc<Bitmap>,
        wrap: Wrap,
    },
    /// 始点と、終点までのベクトル。
    Linear {
        start: Point,
        axis: Point,
        ramp: Ramp,
        wrap: Wrap,
    },
    Radial(Arc<Radial>),
}

/// 多角形の縁から中心へ向かって変わる色。
pub struct Radial {
    points: Vec<Point>,
    center: Point,
    center_color: Color,
    /// 頂点ごとの色。足りなければ、最後の色を使う。
    edges: Vec<Color>,
    /// 中心の色が広がる割合。
    focus: f32,
    ramp: Ramp,
    has_own_colors: bool,
}

/// 範囲の外での繰り返し方。
#[derive(Clone, Copy)]
pub struct Wrap {
    flips: [bool; 2],
    is_clamped: bool,
}

impl Wrap {
    fn new(value: Option<Value>) -> Result<Self> {
        Ok(Self::from_mode(value.map_or(Ok(0), |value| value.int())?))
    }

    fn from_mode(mode: i64) -> Self {
        Self {
            flips: [mode == 1 || mode == 3, mode == 2 || mode == 3],
            is_clamped: mode == 4,
        }
    }

    /// 0 以上 1 未満に直す。範囲の外に何も描かないときは `None`。
    fn apply(&self, position: f32, axis: usize) -> Option<f32> {
        if self.is_clamped {
            return (0.0..1.0).contains(&position).then_some(position);
        }
        let turned = position.rem_euclid(1.0);
        let is_flipped = self.flips[axis] && position.floor() as i64 % 2 != 0;
        Some(if is_flipped {
            1.0 - f32::EPSILON - turned
        } else {
            turned
        })
    }
}

/// 位置ごとの色。
#[derive(Clone)]
pub struct Ramp(Vec<(f32, Color)>);

impl Ramp {
    fn at(&self, position: f32) -> Color {
        let next = self.0.partition_point(|(stop, _)| *stop <= position);
        match (
            next.checked_sub(1).and_then(|index| self.0.get(index)),
            self.0.get(next),
        ) {
            (Some((from, before)), Some((to, after))) => {
                blend(*before, *after, (position - from) / (to - from).max(1e-6))
            }
            (Some((_, color)), None) | (None, Some((_, color))) => *color,
            (None, None) => [0.0; 4],
        }
    }

    /// `blend` などの指定に従って、2 つの色の間を作る。自前の色が指定されていれば、第 2 の値が真になる。
    fn new(info: &Object, first: Color, last: Color) -> Result<(Self, bool)> {
        let shape = |name: &str| -> Result<Option<[f32; 2]>> {
            let Some(value) = member(info, name) else {
                return Ok(None);
            };
            if value.as_object().is_some_and(|object| object.items().is_some()) {
                return numbers(&value, ["focus", "scale"]).map(Some);
            }
            let read =
                |name: &str, default: f32| member(info, name).map_or(Ok(default), |value| number(&value));
            Ok(Some([read("focus", 0.5)?, read("scale", 1.0)?]))
        };
        let mixed = |stops: Vec<(f32, f32)>| {
            Self(
                stops
                    .into_iter()
                    .map(|(at, factor)| (at, blend(first, last, factor)))
                    .collect(),
            )
        };
        if let Some(value) = member(info, "interpolationColors") {
            let colors: Vec<_> = list(&value, 0, "presetColors")?
                .iter()
                .map(color)
                .collect::<Result<_>>()?;
            let positions = list(&value, 1, "blendPositions")?
                .iter()
                .map(number)
                .collect::<Result<Vec<_>>>()?;
            return Ok((Self(positions.into_iter().zip(colors).collect()), true));
        }
        if let Some([focus, scale]) = shape("blendTriangularShape")? {
            return Ok((mixed(vec![(0.0, 0.0), (focus, scale), (1.0, 0.0)]), false));
        }
        if let Some([focus, scale]) = shape("blendBellShape")? {
            let bell = |position: f32| {
                let width = if position < focus { focus } else { 1.0 - focus };
                let away = (position - focus) / width.max(1e-6) * 2.5;
                let edge = (-3.125f32).exp();
                ((-away * away / 2.0).exp() - edge) / (1.0 - edge) * scale
            };
            let stops = (0..=32).map(|index| index as f32 / 32.0);
            return Ok((
                mixed(stops.map(|position| (position, bell(position))).collect()),
                false,
            ));
        }
        if let Some(value) = member(info, "blend") {
            let factors = list(&value, 0, "blendFactors")?
                .iter()
                .map(number)
                .collect::<Result<Vec<_>>>()?;
            let positions = list(&value, 1, "blendPositions")?
                .iter()
                .map(number)
                .collect::<Result<Vec<_>>>()?;
            return Ok((mixed(positions.into_iter().zip(factors).collect()), false));
        }
        Ok((mixed(vec![(0.0, 0.0), (1.0, 1.0)]), false))
    }
}

/// 配列の `index` 番目か、辞書の `name` にある配列。
fn list(value: &Value, index: usize, name: &str) -> Result<Vec<Value>> {
    let object = value.object()?;
    let found = object
        .items()
        .and_then(|items| items.borrow().get(index).cloned())
        .or_else(|| member(object, name));
    let Some(found) = found else { return Ok(Vec::new()) };
    Ok(found
        .object()?
        .items()
        .map(|items| items.borrow().clone())
        .unwrap_or_default())
}

fn blend(from: Color, to: Color, ratio: f32) -> Color {
    std::array::from_fn(|index| from[index] + (to[index] - from[index]) * ratio)
}

fn unpack(color: u32) -> Color {
    color.to_le_bytes().map(f32::from)
}

fn pack(color: Color) -> u32 {
    u32::from_le_bytes(color.map(|part| part.round().clamp(0.0, 255.0) as u8))
}

fn color(value: &Value) -> Result<Color> {
    Ok(unpack(value.int()? as u32))
}

impl Brush {
    /// 色か、塗り方の辞書から作る。
    pub fn new(value: &Value) -> Result<Self> {
        let Some(info) = value.as_object() else {
            return Ok(Self::Solid(value.int()? as u32));
        };
        let int = |name: &str, default: i64| member(info, name).map_or(Ok(default), |value| value.int());
        Ok(match int("type", 0)? {
            0 => Self::Solid(int("color", 0xffff_ffff)? as u32),
            1 => {
                let colors = [
                    int("foreColor", 0xffff_ffff)? as u32,
                    int("backColor", 0xff00_0000)? as u32,
                ];
                Self::Hatch {
                    style: int("hatchStyle", 0)?,
                    colors,
                }
            }
            2 => {
                let name = member(info, "image").unwrap_or_default().string()?.to_string();
                let mut image = engine().images.load(&name, 0x1fff_ffff)?.bitmap().clone();
                if let Some(area) = member(info, "dstRect") {
                    let [x, y, width, height] =
                        numbers(&area, ["x", "y", "width", "height"])?.map(|value| value as i32);
                    image = image.crop(krkrz_graphics::Rect::new(x, y, width, height));
                }
                Self::Texture {
                    image: Arc::new(image),
                    wrap: Wrap::new(member(info, "wrapMode"))?,
                }
            }
            3 => Self::radial(info)?,
            4 => Self::linear(info)?,
            _ => return Err(Error::message("ブラシの種類が正しくありません")),
        })
    }

    fn radial(info: &Object) -> Result<Self> {
        let points = member(info, "points").map_or(Ok(Vec::new()), |value| points(&value))?;
        if points.is_empty() {
            return Err(Error::message("ブラシの points が指定されていません"));
        }
        let middle = |axis: usize| points.iter().map(|point| point[axis]).sum::<f32>() / points.len() as f32;
        let center = member(info, "centerPoint")
            .map_or(Ok([middle(0), middle(1)]), |value| numbers(&value, ["x", "y"]))?;
        let center_color = member(info, "centerColor").map_or(Ok([255.0; 4]), |value| color(&value))?;
        let edges = match member(info, "surroundColors") {
            Some(value) => value
                .object()?
                .items()
                .map(|items| items.borrow().clone())
                .unwrap_or_default()
                .iter()
                .map(color)
                .collect::<Result<_>>()?,
            None => vec![[255.0; 4]],
        };
        let focus = member(info, "focusScales")
            .map_or(Ok([0.0; 2]), |value| numbers(&value, ["xScale", "yScale"]))?;
        // 割合だけを求めておき、縁の色とは描くときに混ぜる。
        let (ramp, has_own_colors) = Ramp::new(info, [0.0; 4], [1.0; 4])?;
        Ok(Self::Radial(Arc::new(Radial {
            points,
            center,
            center_color,
            edges,
            focus: focus[0].min(focus[1]).clamp(0.0, 0.99),
            ramp,
            has_own_colors,
        })))
    }

    fn linear(info: &Object) -> Result<Self> {
        let end_color = |name: &str| member(info, name).map_or(Ok([0.0; 4]), |value| color(&value));
        let (start, end) = if let Some(start) = member(info, "point1") {
            let end = member(info, "point2").unwrap_or_else(|| start.clone());
            (numbers(&start, ["x", "y"])?, numbers(&end, ["x", "y"])?)
        } else if let Some(area) = member(info, "rect") {
            let [x, y, width, height] = numbers(&area, ["x", "y", "width", "height"])?;
            match member(info, "angle") {
                Some(angle) => {
                    let mut angle = number(&angle)?.to_radians();
                    if member(info, "isAngleScalable").is_some_and(|value| value.truthy()) {
                        angle = (angle.sin() * height).atan2(angle.cos() * width);
                    }
                    let (sine, cosine) = angle.sin_cos();
                    let half = (width * cosine.abs() + height * sine.abs()) / 2.0;
                    let (middle_x, middle_y) = (x + width / 2.0, y + height / 2.0);
                    (
                        [middle_x - cosine * half, middle_y - sine * half],
                        [middle_x + cosine * half, middle_y + sine * half],
                    )
                }
                None => {
                    // 斜めのときは、反対側の対角線と平行な向きに同じ色が並ぶ。
                    let diagonal = |from: Point, sign: f32| {
                        let scale = 2.0 * width * height / (width * width + height * height).max(1e-6);
                        (from, [from[0] + sign * height * scale, from[1] + width * scale])
                    };
                    match member(info, "mode").map_or(Ok(0), |value| value.int())? {
                        1 => ([x, y], [x, y + height]),
                        2 => diagonal([x, y], 1.0),
                        3 => diagonal([x + width, y], -1.0),
                        _ => ([x, y], [x + width, y]),
                    }
                }
            }
        } else {
            return Err(Error::message(
                "ブラシの point1 と point2 か、rect を指定してください",
            ));
        };
        let (ramp, _) = Ramp::new(info, end_color("color1")?, end_color("color2")?)?;
        Ok(Self::Linear {
            start,
            axis: [end[0] - start[0], end[1] - start[1]],
            ramp,
            wrap: Wrap::new(member(info, "wrapMode"))?,
        })
    }

    /// `wrap` は GDI+ の番号で表す。
    pub fn texture(image: Arc<Bitmap>, wrap: i64) -> Self {
        let wrap = Wrap::from_mode(wrap);
        Self::Texture { image, wrap }
    }

    pub fn between(ends: [Point; 2], colors: [u32; 2], wrap: i64) -> Self {
        let [start, end] = ends;
        let [first, last] = colors.map(unpack);
        Self::Linear {
            start,
            axis: [end[0] - start[0], end[1] - start[1]],
            ramp: Ramp(vec![(0.0, first), (1.0, last)]),
            wrap: Wrap::from_mode(wrap),
        }
    }

    /// `at` は図形の座標、`pixel` は画面の座標。
    pub fn color(&self, at: Point, pixel: [i32; 2]) -> u32 {
        match self {
            Self::Solid(color) => *color,
            Self::Hatch { style, colors } => {
                let [front, back] = *colors;
                match hatch::level(*style, pixel[0], pixel[1]).unwrap_or(0) {
                    255 => front,
                    0 => back,
                    level => {
                        let (front, back) = (unpack(front), unpack(back));
                        let ratio = level as f32 / 255.0;
                        pack(std::array::from_fn(|part| {
                            back[part] + (front[part] - back[part]) * ratio
                        }))
                    }
                }
            }
            Self::Texture { image, wrap } => {
                let place = |axis: usize, length: i32| {
                    let position = wrap.apply(at[axis] / length as f32, axis)?;
                    Some(((position * length as f32) as i32).min(length - 1))
                };
                place(0, image.width())
                    .zip(place(1, image.height()))
                    .and_then(|(x, y)| image.get(x, y))
                    .unwrap_or(0)
            }
            Self::Linear {
                start,
                axis,
                ramp,
                wrap,
            } => {
                let length = (axis[0] * axis[0] + axis[1] * axis[1]).max(1e-6);
                let position = ((at[0] - start[0]) * axis[0] + (at[1] - start[1]) * axis[1]) / length;
                wrap.apply(position, 0)
                    .map_or(0, |position| pack(ramp.at(position)))
            }
            Self::Radial(radial) => radial.color(at),
        }
    }
}

impl Radial {
    fn color(&self, at: Point) -> u32 {
        let away = [at[0] - self.center[0], at[1] - self.center[1]];
        let count = self.points.len();
        for (index, from) in self.points.iter().enumerate() {
            let to = self.points[(index + 1) % count];
            let from_center = [from[0] - self.center[0], from[1] - self.center[1]];
            let edge = [to[0] - from[0], to[1] - from[1]];
            let area = away[0] * edge[1] - away[1] * edge[0];
            if area.abs() < 1e-9 {
                continue;
            }
            // 中心から見て `reach` 倍のところに縁がある。
            let reach = (from_center[0] * edge[1] - from_center[1] * edge[0]) / area;
            let along = (from_center[0] * away[1] - from_center[1] * away[0]) / area;
            if reach <= 0.0 || !(0.0..=1.0).contains(&along) {
                continue;
            }
            if reach < 1.0 {
                return 0;
            }
            let inside = ((1.0 - 1.0 / reach) / (1.0 - self.focus)).min(1.0);
            let color = self.ramp.at(inside);
            if self.has_own_colors {
                return pack(color);
            }
            let edge_color =
                |index: usize| *self.edges.get(index).or(self.edges.last()).unwrap_or(&[255.0; 4]);
            let outer = blend(edge_color(index), edge_color((index + 1) % count), along);
            return pack(blend(outer, self.center_color, color[0]));
        }
        let center = if self.has_own_colors {
            self.ramp.at(1.0)
        } else {
            self.center_color
        };
        if away == [0.0; 2] { pack(center) } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_position() {
        let ramp = Ramp(vec![(0.0, unpack(0xff00_0000)), (1.0, unpack(0xffff_ffff))]);
        let wrap = Wrap {
            flips: [true, false],
            is_clamped: false,
        };
        let linear = Brush::Linear {
            start: [0.0, 0.0],
            axis: [100.0, 0.0],
            ramp,
            wrap,
        };
        let level = |x: f32| linear.color([x, 5.0], [0, 0]) & 0xff;
        assert_eq!([level(0.0), level(50.0), level(150.0)], [0, 128, 127]);

        let radial = Radial {
            points: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            center: [5.0, 5.0],
            center_color: unpack(0xffff_ffff),
            edges: vec![unpack(0xff00_0000)],
            focus: 0.0,
            ramp: Ramp(vec![(0.0, [0.0; 4]), (1.0, [1.0; 4])]),
            has_own_colors: false,
        };
        assert_eq!(radial.color([5.0, 5.0]), 0xffff_ffff);
        assert_eq!(radial.color([7.5, 5.0]) & 0xff, 128);
        assert_eq!(radial.color([12.0, 5.0]), 0);
    }
}
