//! 図形の輪郭を描くペン。

use krkrz_tjs2::{Object, Result, Value};
use tiny_skia::{LineCap, LineJoin, Path, PathBuilder, PathSegment, Stroke, StrokeDash};

use super::{compound, member, number, shape::add_lines};

#[derive(Clone)]
pub struct Pen {
    stroke: Stroke,
    /// 線の始まりと終わりにつける飾り。
    ends: [End; 2],
    /// 線を幅の方向に分けるときの、それぞれの始まりと終わり。太さに対する割合。
    stripes: Vec<[f32; 2]>,
    /// 図形の内側だけに描く。
    pub is_inset: bool,
}

#[derive(Clone, Copy)]
enum End {
    None,
    Square,
    Round,
    Diamond,
    /// 幅と長さ。線の太さに対する割合。
    Arrow(f32, f32),
}

fn reals(value: &Value) -> Result<Vec<f32>> {
    value
        .object()?
        .items()
        .map(|items| items.borrow().clone())
        .unwrap_or_default()
        .iter()
        .map(number)
        .collect()
}

fn line_join(kind: i64) -> LineJoin {
    match kind {
        1 => LineJoin::Bevel,
        2 => LineJoin::Round,
        3 => LineJoin::MiterClip,
        _ => LineJoin::Miter,
    }
}

fn set_cap(kind: i64, stroke: &mut Stroke, end: &mut End) {
    match kind {
        1 => stroke.line_cap = LineCap::Square,
        2 => stroke.line_cap = LineCap::Round,
        0x11 => *end = End::Square,
        0x12 => *end = End::Round,
        0x13 => *end = End::Diamond,
        0x14 => *end = End::Arrow(2.0, 1.7),
        _ => {}
    }
}

fn dash_lengths(style: i64) -> Vec<f32> {
    match style {
        1 => vec![3.0, 1.0],
        2 => vec![1.0, 1.0],
        3 => vec![3.0, 1.0, 1.0, 1.0],
        4 => vec![3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        _ => Vec::new(),
    }
}

/// 長さは、線の太さに対する割合。空なら実線。
fn dashes(mut lengths: Vec<f32>, offset: f32, width: f32) -> Option<StrokeDash> {
    if lengths.len() % 2 == 1 {
        lengths.extend(lengths.clone());
    }
    let lengths = lengths.into_iter().map(|length| length * width).collect();
    StrokeDash::new(lengths, offset * width)
}

impl Pen {
    pub fn with_width(width: f32) -> Self {
        Self {
            stroke: Stroke {
                width,
                miter_limit: 10.0,
                ..Stroke::default()
            },
            ends: [End::None; 2],
            stripes: Vec::new(),
            is_inset: false,
        }
    }

    /// 引数は GDI+ の番号で表す。
    pub fn set_shape(&mut self, caps: [i64; 2], join: i64, miter_limit: f32) {
        for (end, cap) in self.ends.iter_mut().zip(caps) {
            set_cap(cap, &mut self.stroke, end);
        }
        self.stroke.line_join = line_join(join);
        self.stroke.miter_limit = miter_limit;
    }

    /// `lengths` が空なら、`style` の番号が表す破線にする。
    pub fn set_dash(&mut self, style: i64, lengths: Vec<f32>, offset: f32) {
        let lengths = if lengths.is_empty() {
            dash_lengths(style)
        } else {
            lengths
        };
        self.stroke.dash = dashes(lengths, offset, self.stroke.width);
    }

    /// 太さか、ペンの辞書から作る。
    pub fn new(value: &Value) -> Result<Self> {
        let mut stroke = Stroke::default();
        let Some(info) = value.as_object() else {
            return Ok(Self::with_width(if value.is_void() {
                1.0
            } else {
                number(value)?
            }));
        };
        let int = |name: &str| member(info, name).map_or(Ok(0), |value| value.int());
        stroke.width = member(info, "width").map_or(Ok(1.0), |width| number(&width))?;
        stroke.line_join = line_join(int("lineJoin")?);
        stroke.miter_limit = member(info, "miterLimit").map_or(Ok(10.0), |limit| number(&limit))?;
        let mut ends = [End::None; 2];
        for (end, name) in ends.iter_mut().zip(["startCap", "endCap"]) {
            let Some(cap) = member(info, name) else { continue };
            let cap = match cap.as_object() {
                Some(arrow) => {
                    let size =
                        |name: &str| member(arrow, name).map_or(Ok(stroke.width), |value| number(&value));
                    *end = End::Arrow(size("width")?, size("height")?);
                    continue;
                }
                None => cap.int()?,
            };
            set_cap(cap, &mut stroke, end);
        }
        stroke.dash = Self::dash(info, stroke.width)?;
        let stripes = member(info, "compoundArray").map_or(Ok(Vec::new()), |places| reals(&places))?;
        Ok(Self {
            stroke,
            ends,
            stripes: stripes.as_chunks().0.to_vec(),
            is_inset: int("alignment")? == 1,
        })
    }

    fn dash(info: &Object, width: f32) -> Result<Option<StrokeDash>> {
        let Some(style) = member(info, "dashStyle") else {
            return Ok(None);
        };
        let lengths = if style.as_object().is_some() {
            reals(&style)?
        } else {
            dash_lengths(style.int()?)
        };
        let offset = member(info, "dashOffset").map_or(Ok(0.0), |value| number(&value))?;
        Ok(dashes(lengths, offset, width))
    }

    /// 描く線を囲む輪郭。
    pub fn outline(&self, path: &Path) -> Option<Path> {
        let mut stroke = self.stroke.clone();
        if self.is_inset {
            stroke.width *= 2.0;
        }
        let dashed = stroke.dash.as_ref().and_then(|dash| path.dash(dash, 1.0));
        let line = dashed.as_ref().unwrap_or(path);
        let line = if self.stripes.is_empty() {
            line.stroke(&stroke, 1.0)?
        } else {
            compound::outline(line, stroke.width, stroke.miter_limit, &self.stripes)?
        };
        if self.ends.iter().all(|end| matches!(end, End::None)) {
            return Some(line);
        }
        let mut builder = PathBuilder::new();
        builder.push_path(&line);
        for (first, second, last_before, last) in open_ends(path) {
            self.add_end(&mut builder, self.ends[0], first, second);
            self.add_end(&mut builder, self.ends[1], last, last_before);
        }
        builder.finish()
    }

    /// `tip` に、`from` から来た向きの飾りを足す。
    fn add_end(&self, builder: &mut PathBuilder, end: End, tip: [f32; 2], from: [f32; 2]) {
        let (x, y) = (tip[0] - from[0], tip[1] - from[1]);
        let length = x.hypot(y).max(1e-6);
        let width = self.stroke.width;
        let (x, y) = (x / length * width, y / length * width);
        // 線の向きと、それに直角な向きで表した位置。
        let place = |along: f32, aside: f32| [tip[0] + x * along - y * aside, tip[1] + y * along + x * aside];
        match end {
            End::None => {}
            End::Square => add_lines(
                builder,
                &[
                    place(-1.0, -1.0),
                    place(1.0, -1.0),
                    place(1.0, 1.0),
                    place(-1.0, 1.0),
                ],
                true,
            ),
            End::Diamond => add_lines(
                builder,
                &[
                    place(1.0, 0.0),
                    place(0.0, 1.0),
                    place(-1.0, 0.0),
                    place(0.0, -1.0),
                ],
                true,
            ),
            End::Round => builder.push_circle(tip[0], tip[1], width),
            End::Arrow(across, along) => add_lines(
                builder,
                &[
                    place(0.0, 0.0),
                    place(-along, across / 2.0),
                    place(-along, -across / 2.0),
                ],
                true,
            ),
        }
    }
}

type Ends = ([f32; 2], [f32; 2], [f32; 2], [f32; 2]);

/// 閉じていない線ごとの、最初の 2 点と最後の 2 点。
fn open_ends(path: &Path) -> Vec<Ends> {
    let mut lines: Vec<Vec<[f32; 2]>> = Vec::new();
    for segment in path.segments() {
        let points: &[tiny_skia::Point] = match &segment {
            PathSegment::MoveTo(point) => {
                lines.push(vec![[point.x, point.y]]);
                continue;
            }
            PathSegment::LineTo(point) => &[*point],
            PathSegment::QuadTo(first, second) => &[*first, *second],
            PathSegment::CubicTo(first, second, third) => &[*first, *second, *third],
            PathSegment::Close => {
                lines.pop();
                continue;
            }
        };
        if let Some(line) = lines.last_mut() {
            line.extend(points.iter().map(|point| [point.x, point.y]));
        }
    }
    let ends = |line: Vec<[f32; 2]>| {
        (line.len() > 1).then(|| (line[0], line[1], line[line.len() - 2], line[line.len() - 1]))
    };
    lines.into_iter().filter_map(ends).collect()
}
