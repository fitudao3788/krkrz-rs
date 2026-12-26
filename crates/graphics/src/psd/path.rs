//! ベクターマスクなどのパス。塗りと線を、画素を覆う割合に直す。

use std::{f64::consts::TAU, io};

use super::{Psd, layer::Layer, reader::Reader};

/// 曲線を折れ線にするときの、ずれの上限。
pub const TOLERANCE: f64 = 0.1;
/// パスの記録 1 つの長さ。
const RECORD: usize = 26;

pub type Point = (f64, f64);

/// 曲線の頂点。前と後の区間の、制御点を持つ。
#[derive(Clone, Copy, Debug)]
pub struct Knot {
    pub preceding: Point,
    pub anchor: Point,
    pub leaving: Point,
    pub is_linked: bool,
}

#[derive(Clone, Debug)]
pub struct Subpath {
    pub is_closed: bool,
    /// 前のものとの重ね方。-1 はひとまとまり、0 は中マド、1 は結合、2 は型抜き、3 は交差。
    pub operation: i32,
    pub index: i32,
    pub knots: Vec<Knot>,
}

/// 座標は、文書の大きさを 1 とする。`scaled` で画素に直す。
#[derive(Clone, Debug, Default)]
pub struct Path {
    pub subpaths: Vec<Subpath>,
    /// 全体を塗った状態から始めるか。
    pub initial_fill: Option<i32>,
    /// 上、左、下、右、解像度。
    pub clipboard: Option<[f64; 5]>,
}

#[derive(Clone, Debug)]
pub struct VectorMask {
    pub key: [u8; 4],
    flags: u32,
    pub path: Path,
}

/// 文書に保存されたパス。
#[derive(Clone, Debug)]
pub struct SavedPath {
    pub id: u16,
    pub raw_name: Vec<u8>,
    pub name: Option<String>,
    pub path: Path,
}

fn fixed(reader: &mut Reader) -> io::Result<f64> {
    Ok(f64::from(reader.int()?) / f64::from(1 << 24))
}

fn point(reader: &mut Reader) -> io::Result<Point> {
    let y = fixed(reader)?;
    Ok((fixed(reader)?, y))
}

impl Path {
    fn read(bytes: &[u8]) -> Self {
        let mut path = Self::default();
        for record in bytes.as_chunks::<RECORD>().0 {
            // 決まった長さなので、途中で終わることはない。
            let _ = path.read_record(&mut Reader::new(record));
        }
        path
    }

    fn read_record(&mut self, reader: &mut Reader) -> io::Result<()> {
        match reader.short()? {
            kind @ (0 | 3) => {
                reader.take(2)?;
                let operation = (reader.short()? as i16).into();
                reader.take(6)?;
                self.subpaths.push(Subpath {
                    is_closed: kind == 0,
                    operation,
                    index: reader.int()?,
                    knots: Vec::new(),
                });
            }
            kind @ (1 | 2 | 4 | 5) => {
                if let Some(subpath) = self.subpaths.last_mut() {
                    subpath.knots.push(Knot {
                        preceding: point(reader)?,
                        anchor: point(reader)?,
                        leaving: point(reader)?,
                        is_linked: matches!(kind, 1 | 4),
                    });
                }
            }
            7 => {
                let mut sides = [0.0; 5];
                for side in &mut sides {
                    *side = fixed(reader)?;
                }
                self.clipboard = Some(sides);
            }
            8 => self.initial_fill = Some(reader.short()?.into()),
            _ => {}
        }
        Ok(())
    }

    pub fn scaled(&self, width: f64, height: f64) -> Self {
        let mut path = self.clone();
        for knot in path.subpaths.iter_mut().flat_map(|subpath| &mut subpath.knots) {
            for (x, y) in [&mut knot.preceding, &mut knot.anchor, &mut knot.leaving] {
                *x *= width;
                *y *= height;
            }
        }
        path
    }

    fn starts_filled(&self) -> bool {
        self.initial_fill == Some(1)
    }

    /// すべての点を囲む範囲の、左、上、右、下。
    pub fn bounds(&self) -> Option<[f64; 4]> {
        let knots = self.subpaths.iter().flat_map(|subpath| &subpath.knots);
        let points = knots.flat_map(|knot| [knot.preceding, knot.anchor, knot.leaving]);
        points.fold(None, |bounds, (x, y)| {
            let [left, top, right, bottom] = bounds.unwrap_or([x, y, x, y]);
            Some([left.min(x), top.min(y), right.max(x), bottom.max(y)])
        })
    }

    /// 塗りが覆う割合。
    pub fn fill(&self, view: View) -> Vec<f32> {
        let is_filled = self.starts_filled() && self.subpaths.is_empty();
        let mut covered = vec![if is_filled { 1.0 } else { 0.0 }; view.width * view.height];
        let groups = self.subpaths.chunk_by(|_, next| next.operation == -1);
        for (number, group) in groups.enumerate() {
            let mut area = Coverage::new(view);
            for subpath in group.iter().filter(|subpath| subpath.knots.len() > 1) {
                area.polygon(&subpath.flatten(TOLERANCE).points());
            }
            let operation = group[0].operation;
            if number == 0 && matches!(operation, 2 | 3) {
                covered.iter_mut().for_each(|value| *value = 1.0 - *value);
            }
            for (value, added) in covered.iter_mut().zip(area.resolve()) {
                *value = match operation {
                    0 => *value + added - 2.0 * *value * added,
                    2 => (*value - added).max(0.0),
                    3 => *value * added,
                    _ => unite(*value, added),
                };
            }
        }
        covered
    }

    /// 線が覆う割合。
    pub fn stroke(&self, view: View, style: &StrokeStyle) -> Vec<f32> {
        let (mut centered, mut sided) = (Coverage::new(view), Coverage::new(view));
        let mut dashes: Vec<f64> = style.dashes.iter().map(|dash| dash.max(0.0)).collect();
        if dashes.len() % 2 == 1 {
            dashes.extend_from_within(..);
        }
        if dashes.iter().sum::<f64>() <= 1e-9 {
            dashes.clear();
        }
        let is_sided = style.alignment != Alignment::Center;
        for subpath in self.subpaths.iter().filter(|_| style.width > 0.0) {
            let line = subpath.flatten(TOLERANCE);
            let has_sides = is_sided && line.is_closed;
            let (area, half) = if has_sides {
                (&mut sided, style.width)
            } else {
                (&mut centered, style.width / 2.0)
            };
            if dashes.is_empty() {
                line.stroke(area, style, half);
            } else {
                let parts = line.dashed(&dashes, style.dash_offset);
                parts.iter().for_each(|part| part.stroke(area, style, half));
            }
        }
        let mut covered = centered.resolve();
        if is_sided {
            // 内側や外側の線は、倍の幅で描いてから、反対の側を隠す。
            let inside = self.fill(view);
            for ((value, side), inside) in covered.iter_mut().zip(sided.resolve()).zip(inside) {
                let shown = if style.alignment == Alignment::Inside {
                    inside
                } else {
                    1.0 - inside
                };
                *value = unite(*value, side * shown);
            }
        }
        covered
    }
}

/// 重なるかもしれない 2 つの、少なくとも片方が覆う割合。
fn unite(one: f32, other: f32) -> f32 {
    one + other - one * other
}

/// 描く範囲。`left` と `top` は、左上の画素の座標。
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub left: f64,
    pub top: f64,
    pub width: usize,
    pub height: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    Outside,
    Inside,
    #[default]
    Center,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Join {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Debug)]
pub struct StrokeStyle {
    pub width: f64,
    pub alignment: Alignment,
    pub cap: Cap,
    pub join: Join,
    /// とがらせる長さの、線の幅に対する上限。
    pub miter_limit: f64,
    /// 線と間隔の長さ。
    pub dashes: Vec<f64>,
    pub dash_offset: f64,
}

impl StrokeStyle {
    /// パスからはみ出す長さの上限。
    pub fn reach(&self) -> f64 {
        let sharp = if self.join == Join::Miter {
            self.miter_limit.clamp(1.0, 10.0)
        } else {
            1.0
        };
        self.width
            * if self.cap == Cap::Square {
                sharp.max(1.5)
            } else {
                sharp
            }
    }
}

/// 折れ線。頂点ごとに、曲線の途中でない角かどうかを持つ。
#[derive(Clone, Debug, Default)]
pub struct Polyline {
    vertices: Vec<(Point, bool)>,
    is_closed: bool,
}

fn distance(from: Point, to: Point) -> f64 {
    (to.0 - from.0).hypot(to.1 - from.1)
}

fn is_same(one: Point, other: Point) -> bool {
    (one.0 - other.0).abs() < 1e-9 && (one.1 - other.1).abs() < 1e-9
}

/// 制御点が、どちらも端を結ぶ線の上にあるか。
fn is_straight(start: Point, controls: [Point; 2], end: Point) -> bool {
    let (dx, dy) = (end.0 - start.0, end.1 - start.1);
    let length = dx * dx + dy * dy;
    controls.into_iter().all(|control| {
        if length < 1e-18 {
            return is_same(control, start);
        }
        let (x, y) = (control.0 - start.0, control.1 - start.1);
        let (along, off) = ((x * dx + y * dy) / length, x * dy - y * dx);
        (-1e-9..=1.0 + 1e-9).contains(&along) && off * off / length < 1e-12
    })
}

impl Subpath {
    pub fn flatten(&self, tolerance: f64) -> Polyline {
        let mut line = Polyline {
            vertices: Vec::new(),
            is_closed: self.is_closed,
        };
        let Some(first) = self.knots.first() else {
            return line;
        };
        line.push(first.anchor, true);
        let following = self.knots.iter().skip(1);
        let following = following.chain(self.is_closed.then_some(first));
        for (from, to) in self.knots.iter().zip(following) {
            line.curve(from.anchor, [from.leaving, to.preceding], to.anchor, tolerance);
        }
        if self.is_closed
            && let [(first, _), .., (last, _)] = line.vertices[..]
            && is_same(first, last)
        {
            line.vertices.pop();
        }
        line.is_closed &= line.vertices.len() > 2;
        line
    }
}

impl Polyline {
    pub fn points(&self) -> Vec<Point> {
        self.vertices.iter().map(|(point, _)| *point).collect()
    }

    fn push(&mut self, point: Point, is_corner: bool) {
        match self.vertices.last_mut() {
            Some((last, was_corner)) if is_same(*last, point) => *was_corner |= is_corner,
            _ => self.vertices.push((point, is_corner)),
        }
    }

    fn curve(&mut self, start: Point, [first, second]: [Point; 2], end: Point, tolerance: f64) {
        if is_straight(start, [first, second], end) {
            self.push(end, true);
            return;
        }
        let bend = |from: Point, by: Point, to: Point| {
            (from.0 - 2.0 * by.0 + to.0).hypot(from.1 - 2.0 * by.1 + to.1)
        };
        let largest = bend(start, first, second).max(bend(first, second, end));
        let count = (0.75 * largest / tolerance.max(1e-3))
            .sqrt()
            .ceil()
            .clamp(1.0, 1024.0);
        for step in 1..=count as usize {
            let after = step as f64 / count;
            let before = 1.0 - after;
            let weights = [
                before * before * before,
                3.0 * before * before * after,
                3.0 * before * after * after,
                after * after * after,
            ];
            let points = [start, first, second, end];
            let along = |axis: fn(&Point) -> f64| -> f64 {
                points
                    .iter()
                    .zip(weights)
                    .map(|(point, weight)| axis(point) * weight)
                    .sum()
            };
            self.push(
                (along(|point| point.0), along(|point| point.1)),
                step == count as usize,
            );
        }
    }

    /// 線分ごとの、始点と終点。
    fn segments(&self) -> Vec<(Point, Point)> {
        let points = self.points();
        let end = points.first().filter(|_| self.is_closed);
        let following = points.iter().skip(1).chain(end);
        points.iter().copied().zip(following.copied()).collect()
    }

    fn stroke(&self, area: &mut Coverage, style: &StrokeStyle, half: f64) {
        let segments = self.segments();
        if segments.is_empty() {
            if let [(point, _)] = self.vertices[..] {
                match style.cap {
                    Cap::Round => area.circle(point, half),
                    Cap::Square => area.quad(point, (half, 0.0), (0.0, half)),
                    Cap::Butt => {}
                }
            }
            return;
        }
        let directions: Vec<Point> = segments
            .iter()
            .map(|(from, to)| {
                let length = distance(*from, *to);
                if length > 1e-12 {
                    ((to.0 - from.0) / length, (to.1 - from.1) / length)
                } else {
                    (1.0, 0.0)
                }
            })
            .collect();
        for ((from, to), (x, y)) in segments.iter().zip(&directions) {
            let (x, y) = (-y * half, x * half);
            area.convex(&[
                (from.0 + x, from.1 + y),
                (to.0 + x, to.1 + y),
                (to.0 - x, to.1 - y),
                (from.0 - x, from.1 - y),
            ]);
        }
        for (index, (vertex, is_corner)) in self.vertices.iter().enumerate() {
            let before = index
                .checked_sub(1)
                .or(self.is_closed.then_some(segments.len() - 1));
            if let (Some(before), Some(after)) = (before, directions.get(index)) {
                let join = if *is_corner { style.join } else { Join::Bevel };
                area.join(
                    *vertex,
                    [directions[before], *after],
                    half,
                    join,
                    style.miter_limit,
                );
            }
        }
        if !self.is_closed {
            let ends = [
                (segments[0].0, directions[0], -half),
                (
                    segments[segments.len() - 1].1,
                    directions[directions.len() - 1],
                    half,
                ),
            ];
            for (point, (x, y), reach) in ends {
                match style.cap {
                    Cap::Round => area.circle(point, half),
                    Cap::Square => {
                        let middle = (point.0 + x * reach / 2.0, point.1 + y * reach / 2.0);
                        area.quad(middle, (x * half / 2.0, y * half / 2.0), (-y * half, x * half));
                    }
                    Cap::Butt => {}
                }
            }
        }
    }

    /// 破線の、線のある部分。
    fn dashed(&self, dashes: &[f64], offset: f64) -> Vec<Self> {
        /// 細かすぎる破線で、際限なく分けないための上限。
        const MOST: usize = 4_000_000;
        let mut offset = offset.rem_euclid(dashes.iter().sum());
        let mut number = 0;
        while offset > 0.0 && offset >= dashes[number] {
            offset -= dashes[number];
            number = (number + 1) % dashes.len();
        }
        let mut rest = dashes[number] - offset;
        let (mut parts, mut part) = (Vec::new(), Self::default());
        if number % 2 == 0 {
            part.vertices.extend(self.vertices.first());
        }
        for (index, (mut from, to)) in self.segments().into_iter().enumerate() {
            let mut length = distance(from, to);
            while length > rest {
                if parts.len() > MOST {
                    return parts;
                }
                let along = rest / length;
                from = (from.0 + (to.0 - from.0) * along, from.1 + (to.1 - from.1) * along);
                part.vertices.push((from, false));
                if number % 2 == 0 {
                    parts.push(std::mem::take(&mut part));
                }
                length -= rest;
                number = (number + 1) % dashes.len();
                rest = dashes[number];
            }
            rest -= length;
            if number % 2 == 0 {
                part.vertices
                    .push(self.vertices[(index + 1) % self.vertices.len()]);
            }
        }
        if part.vertices.len() > 1 {
            parts.push(part);
        }
        parts
    }
}

/// 辺を重ねて、画素を覆う割合を求める。
struct Coverage {
    view: View,
    /// 行ごとの、左隣との差。
    changes: Vec<f32>,
}

impl Coverage {
    fn new(view: View) -> Self {
        Self {
            view,
            changes: vec![0.0; (view.width + 2) * view.height],
        }
    }

    fn edge(&mut self, from: Point, to: Point) {
        let place = |(x, y): Point| {
            (
                (x - self.view.left).clamp(0.0, self.view.width as f64),
                y - self.view.top,
            )
        };
        let (from, to) = (place(from), place(to));
        if (from.1 - to.1).abs() < 1e-9 {
            return;
        }
        let (from, to, direction) = if from.1 > to.1 {
            (to, from, -1.0)
        } else {
            (from, to, 1.0)
        };
        let slope = (to.0 - from.0) / (to.1 - from.1);
        let line = self.view.width + 2;
        let last = to.1.ceil().clamp(0.0, self.view.height as f64) as usize;
        for row in from.1.max(0.0) as usize..last {
            let (top, bottom) = (from.1.max(row as f64), to.1.min((row + 1) as f64));
            let height = (bottom - top) * direction;
            let at = |y: f64| from.0 + (y - from.1) * slope;
            let (start, end) = (at(top).min(at(bottom)), at(top).max(at(bottom)));
            let changes = &mut self.changes[row * line..][..line];
            // ある縦線より左にある、辺の割合の合計。
            let left_of = |x: f64| {
                if end - start < 1e-9 {
                    return (x - start).max(0.0);
                }
                let inside = (x - start).clamp(0.0, end - start);
                inside * inside / (2.0 * (end - start)) + (x - end).max(0.0)
            };
            let first = start as usize;
            let mut before = 0.0;
            let mut reached = 0.0;
            let last = (end.ceil() as usize).min(line - 1);
            for (column, change) in changes.iter_mut().enumerate().take(last + 1).skip(first) {
                let covered = left_of((column + 1) as f64);
                let own = covered - before;
                *change += ((own - reached) * height) as f32;
                (before, reached) = (covered, own);
            }
        }
    }

    fn polygon(&mut self, points: &[Point]) {
        let following = points.iter().cycle().skip(1);
        points
            .iter()
            .zip(following)
            .for_each(|(from, to)| self.edge(*from, *to));
    }

    /// 重なっても打ち消し合わないように、向きをそろえて加える。
    fn convex(&mut self, points: &[Point]) {
        let following = points.iter().cycle().skip(1);
        let area: f64 = points
            .iter()
            .zip(following)
            .map(|(from, to)| from.0 * to.1 - from.1 * to.0)
            .sum();
        if area >= 0.0 {
            self.polygon(points);
        } else {
            let reversed: Vec<Point> = points.iter().rev().copied().collect();
            self.polygon(&reversed);
        }
    }

    /// `middle` から、2 つの向きに広げた平行四辺形。
    fn quad(&mut self, middle: Point, one: Point, other: Point) {
        self.convex(
            &[(1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (-1.0, 1.0)].map(|(a, b)| {
                (
                    middle.0 + one.0 * a + other.0 * b,
                    middle.1 + one.1 * a + other.1 * b,
                )
            }),
        );
    }

    fn circle(&mut self, center: Point, radius: f64) {
        if radius <= 0.0 {
            return;
        }
        let step = 2.0 * (1.0 - TOLERANCE.min(radius) / radius).acos();
        let count = (TAU / step.max(1e-3)).ceil().clamp(8.0, 256.0);
        let points: Vec<Point> = (0..count as usize)
            .map(|index| {
                let (sin, cos) = (TAU * index as f64 / count).sin_cos();
                (center.0 + radius * cos, center.1 + radius * sin)
            })
            .collect();
        self.convex(&points);
    }

    /// 線分のつなぎ目の、外側のすき間を埋める。
    fn join(&mut self, at: Point, [before, after]: [Point; 2], half: f64, join: Join, limit: f64) {
        let turn = before.0 * after.1 - before.1 * after.0;
        let ahead = before.0 * after.0 + before.1 * after.1;
        if turn.abs() < 1e-12 && ahead > 0.0 {
            return;
        }
        if join == Join::Round {
            self.circle(at, half);
            return;
        }
        let side = if turn > 0.0 { -half } else { half };
        let outward = |(x, y): Point| (-y * side, x * side);
        let (one, other) = (outward(before), outward(after));
        let corner = |(x, y): Point| (at.0 + x, at.1 + y);
        let sharpness = 1.0 / ((1.0 + ahead) / 2.0).max(1e-18).sqrt();
        if join == Join::Miter && sharpness <= limit {
            let middle = (one.0 + other.0, one.1 + other.1);
            let reach = half * sharpness / middle.0.hypot(middle.1);
            if reach.is_finite() {
                let tip = (middle.0 * reach, middle.1 * reach);
                self.convex(&[at, corner(one), corner(tip), corner(other)]);
                return;
            }
        }
        self.convex(&[at, corner(one), corner(other)]);
    }

    fn resolve(&self) -> Vec<f32> {
        let mut covered = Vec::with_capacity(self.view.width * self.view.height);
        for line in self.changes.chunks_exact(self.view.width + 2) {
            let mut sum = 0.0;
            covered.extend(line[..self.view.width].iter().map(|change| {
                sum += change;
                f32::abs(sum).min(1.0)
            }));
        }
        covered
    }
}

impl VectorMask {
    pub fn is_inverted(&self) -> bool {
        self.flags & 1 != 0
    }

    pub fn is_unlinked(&self) -> bool {
        self.flags & 2 != 0
    }

    pub fn is_disabled(&self) -> bool {
        self.flags & 4 != 0
    }
}

impl Layer {
    pub fn vector_mask(&self) -> Option<VectorMask> {
        let mut blocks = self.blocks.iter().rev();
        let block = blocks.find(|block| matches!(&block.key, b"vmsk" | b"vsms"))?;
        let (head, records) = block.content.split_at_checked(8)?;
        Some(VectorMask {
            key: block.key,
            flags: u32::from_be_bytes(*head.last_chunk()?),
            path: Path::read(records),
        })
    }
}

impl Psd {
    /// 保存されたパスと、作業中のパス。
    pub fn paths(&self) -> Vec<SavedPath> {
        let names = self.path_names();
        let mut names = names.into_iter();
        let resources = self.resources.iter();
        resources
            .filter(|resource| matches!(resource.id, 1025 | 2000..=2997))
            .map(|resource| SavedPath {
                id: resource.id,
                raw_name: resource.name.clone(),
                name: if resource.id == 1025 {
                    None
                } else {
                    names.next().flatten()
                },
                path: Path::read(&resource.content),
            })
            .collect()
    }

    fn path_names(&self) -> Vec<Option<String>> {
        let block = self.document_block(b"pths").and_then(|content| content.get(4..));
        let info = block.and_then(|content| super::Descriptor::read(&mut Reader::new(content)).ok());
        let Some(info) = info else {
            return Vec::new();
        };
        let names = info.list("pathList").iter().map(|item| {
            let name = item.descriptor()?;
            name.get("pathUnicodeName").map(|_| name.text("pathUnicodeName"))
        });
        names.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: View = View {
        left: 0.0,
        top: 0.0,
        width: 6,
        height: 5,
    };

    fn polygon(points: &[Point], operation: i32) -> Subpath {
        let knot = |&point: &Point| Knot {
            preceding: point,
            anchor: point,
            leaving: point,
            is_linked: false,
        };
        Subpath {
            is_closed: true,
            operation,
            index: 0,
            knots: points.iter().map(knot).collect(),
        }
    }

    fn square(left: f64, top: f64, side: f64, operation: i32) -> Subpath {
        let (right, bottom) = (left + side, top + side);
        polygon(
            &[(left, top), (right, top), (right, bottom), (left, bottom)],
            operation,
        )
    }

    fn path(subpaths: Vec<Subpath>) -> Path {
        Path {
            subpaths,
            ..Path::default()
        }
    }

    fn total(covered: &[f32]) -> f32 {
        covered.iter().sum()
    }

    #[test]
    fn covers_part_of_a_pixel() {
        let covered = path(vec![square(0.5, 1.25, 2.0, 1)]).fill(VIEW);
        assert_eq!(covered[6..9], [0.375, 0.75, 0.375]);
        assert_eq!(covered[12..15], [0.5, 1.0, 0.5]);
        assert!((total(&covered) - 4.0).abs() < 1e-5);
    }

    #[test]
    fn covers_a_slope() {
        let covered = path(vec![polygon(&[(0.0, 0.0), (6.0, 0.0), (0.0, 3.0)], 1)]).fill(VIEW);
        assert!((covered[0] - 1.0).abs() < 1e-6);
        assert!((covered[4] - 0.75).abs() < 1e-6 && (covered[5] - 0.25).abs() < 1e-6);
        assert!((total(&covered) - 9.0).abs() < 1e-4);
    }

    #[test]
    fn combines_subpaths() {
        let with = |operation| {
            let covered = path(vec![square(0.0, 0.0, 4.0, 1), square(2.0, 2.0, 2.0, operation)]).fill(VIEW);
            total(&covered)
        };
        assert_eq!([0, 1, 2, 3].map(with), [12.0, 16.0, 12.0, 4.0]);
    }

    #[test]
    fn draws_lines() {
        let style = StrokeStyle {
            width: 1.0,
            alignment: Alignment::Center,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 4.0,
            dashes: Vec::new(),
            dash_offset: 0.0,
        };
        let stroke = |left: f64, style: &StrokeStyle| {
            let frame = path(vec![square(left, left, 3.0, 1)]);
            total(&frame.stroke(VIEW, style))
        };
        // 外側は 4×4、内側は 2×2。
        assert!((stroke(0.5, &style) - 12.0).abs() < 1e-4);
        let sided = |alignment| StrokeStyle {
            alignment,
            ..style.clone()
        };
        assert!((stroke(1.0, &sided(Alignment::Inside)) - 8.0).abs() < 1e-4);
        assert!((stroke(1.0, &sided(Alignment::Outside)) - 16.0).abs() < 1e-4);
        let mut line = square(1.0, 2.0, 4.0, 1);
        line.knots.truncate(2);
        line.is_closed = false;
        let dashed = StrokeStyle {
            dashes: vec![1.0, 1.0],
            cap: Cap::Square,
            ..style
        };
        assert!((total(&path(vec![line.clone()]).stroke(VIEW, &dashed)) - 4.0).abs() < 1.1);
        let round = StrokeStyle {
            cap: Cap::Butt,
            ..dashed
        };
        assert!((total(&path(vec![line]).stroke(VIEW, &round)) - 2.0).abs() < 1e-4);
    }
}
