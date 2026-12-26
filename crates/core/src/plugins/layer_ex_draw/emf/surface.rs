//! GDI の規則で画素を書く画面。

use std::rc::Rc;

use krkrz_graphics::{Bitmap, Mask, Rect};
use tiny_skia::{FillRule, Path, PathSegment, Point, Transform};

use crate::plugins::layer_ex_draw::canvas::{coverage, floor, touched};

/// まだ何も描いていない画素の色。GDI+ は、この色と重ねた結果を残す。
pub const BACKDROP: u32 = 0x000d_0b0c;

/// 塗る色だけを使う論理演算。
pub const COPY_INK: u8 = 0xf0;
pub const COPY_SOURCE: u8 = 0xcc;

#[derive(Clone)]
pub enum Ink {
    Solid(u32),
    /// `back` がなければ、線の間を塗らない。
    Hatch {
        style: u32,
        color: u32,
        back: Option<u32>,
    },
    Pattern(Rc<Bitmap>),
}

impl Ink {
    fn color(&self, x: i32, y: i32) -> Option<u32> {
        match self {
            Self::Solid(color) => Some(*color),
            Self::Hatch { style, color, back } => {
                let (x, y) = (x & 7, y & 7);
                let is_line = match style {
                    0 => y == 3,
                    1 => x == 4,
                    2 => x == y,
                    3 => x + y == 7,
                    4 => y == 3 || x == 4,
                    _ => x == y || x + y == 7,
                };
                if is_line { Some(*color) } else { *back }
            }
            Self::Pattern(image) => image.get(x.rem_euclid(image.width()), y.rem_euclid(image.height())),
        }
    }
}

/// 塗る色、転送元、転送先のビットの組み合わせごとに、結果を `code` のビットで表す論理演算。
fn combine(code: u8, ink: u32, source: u32, dest: u32) -> u32 {
    match code {
        COPY_INK => return ink,
        COPY_SOURCE => return source,
        _ => {}
    }
    let pick = |index: u8, bit: u8, value: u32| if index & bit != 0 { value } else { !value };
    (0..8)
        .filter(|index| code >> index & 1 != 0)
        .map(|index| pick(index, 4, ink) & pick(index, 2, source) & pick(index, 1, dest))
        .fold(0, |result, part| result | part)
}

/// `SetROP2` の番号を、転送元を使わない `combine` の演算に直す。
pub fn ink_operation(mode: u32) -> u8 {
    let table = mode.clamp(1, 16) - 1;
    (0..8u32)
        .filter(|index| table >> ((index >> 2) << 1 | index & 1) & 1 != 0)
        .fold(0, |code, index| code | 1 << index)
}

/// 画像の重ね方。
#[derive(Clone, Copy)]
pub enum Overlay {
    Raster(u8),
    /// 全体の濃さと、画素ごとの不透明度 (色に掛けてある) を使うかどうか。
    Alpha(u32, bool),
    /// この色の画素を書かない。
    Key(u32),
}

pub struct Surface {
    image: Bitmap,
}

/// 描いてよい範囲。`None` なら全体。
pub type Clip = Option<Rc<Mask>>;

fn mix(dest: u32, color: u32, level: u32) -> u32 {
    let channel = |shift: u32| {
        let (dest, color) = (dest >> shift & 0xff, color >> shift & 0xff);
        ((dest * (255 - level) + color * level + 127) / 255) << shift
    };
    channel(16) | channel(8) | channel(0)
}

impl Surface {
    pub fn new(width: i32, height: i32) -> Self {
        Self {
            image: Bitmap::new(width, height, BACKDROP),
        }
    }

    pub fn bounds(&self) -> Rect {
        self.image.bounds()
    }

    /// 描いていない画素を透明にして取り出す。
    pub fn finish(mut self) -> Bitmap {
        self.image
            .pixels_mut()
            .iter_mut()
            .filter(|pixel| **pixel == BACKDROP)
            .for_each(|pixel| *pixel = 0);
        self.image
    }

    /// `make` に、転送先の色を渡して新しい色を作る。
    fn change(&mut self, clip: &Clip, x: i32, y: i32, make: impl FnOnce(u32) -> Option<u32>) {
        let is_open = |clip: &Rc<Mask>| clip.get(x, y).is_some_and(|level| level != 0);
        if !clip.as_ref().is_none_or(is_open) {
            return;
        }
        let Some(dest) = self.image.get(x, y) else { return };
        if let Some(color) = make(dest) {
            self.image.set(x, y, color | 0xff00_0000);
        }
    }

    pub fn mask(&self, path: &Path, rule: FillRule, is_smooth: bool) -> Option<(Rect, Mask)> {
        let bounds = path.bounds();
        let edges = [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()];
        let area = touched(edges).intersect(&self.bounds());
        if area.is_empty() {
            return None;
        }
        Some((area, coverage(path, area, rule, is_smooth)?))
    }

    pub fn fill(&mut self, clip: &Clip, path: &Path, rule: FillRule, ink: &Ink, operation: u8) {
        self.fill_mask(clip, self.mask(path, rule, false), ink, operation);
    }

    /// 輪郭をなめらかにして塗る。
    pub fn fill_smooth(&mut self, clip: &Clip, path: &Path, color: u32) {
        self.fill_mask(
            clip,
            self.mask(path, FillRule::Winding, true),
            &Ink::Solid(color),
            COPY_INK,
        );
    }

    fn fill_mask(&mut self, clip: &Clip, mask: Option<(Rect, Mask)>, ink: &Ink, operation: u8) {
        let Some((area, mask)) = mask else { return };
        for y in area.top..area.bottom {
            for (x, level) in (area.left..).zip(mask.row(y - area.top)) {
                if *level == 0 {
                    continue;
                }
                let Some(color) = ink.color(x, y) else { continue };
                self.change(clip, x, y, |dest| {
                    let color = combine(operation, color, 0, dest);
                    Some(match level {
                        255 => color,
                        level => mix(dest, color, (*level).into()),
                    })
                });
            }
        }
    }

    /// 1 画素の太さの線。`dashes` は、線と隙間の長さの並び。隙間は塗らない。
    pub fn draw_thin(&mut self, clip: &Clip, path: &Path, color: u32, dashes: &[u32], operation: u8) {
        let period: u32 = dashes.iter().sum();
        for line in flattened(path) {
            let mut step = 0;
            for ends in line.windows(2) {
                let [from, to] = [ends[0], ends[1]].map(|point| (point.x.round(), point.y.round()));
                let (across, down) = (to.0 - from.0, to.1 - from.1);
                let length = across.abs().max(down.abs()) as i32;
                for index in 0..length {
                    let rate = index as f32 / length as f32;
                    // ちょうど中間の位置は、手前の画素にする。
                    let nearest = |start: f32, change: f32| (start + change * rate - 0.5).ceil() as i32;
                    let (x, y) = (nearest(from.0, across), nearest(from.1, down));
                    let is_gap = period > 0 && {
                        let mut rest = step % period;
                        let passed = dashes.iter().position(|dash| {
                            let is_here = rest < *dash;
                            rest = rest.wrapping_sub(*dash);
                            is_here
                        });
                        passed.is_some_and(|index| index % 2 == 1)
                    };
                    if !is_gap {
                        self.change(clip, x, y, |dest| Some(combine(operation, color, 0, dest)));
                    }
                    step += 1;
                }
            }
        }
    }

    /// 転送元の `from` (左、上、幅、高さ) を、`place` で 1×1 の正方形から移した範囲に描く。
    pub fn draw_image(
        &mut self,
        clip: &Clip,
        (source, from): (Option<&Bitmap>, [f32; 4]),
        place: Transform,
        (ink, overlay): (&Ink, Overlay),
    ) -> Option<()> {
        let mut corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(Point::from);
        place.map_points(&mut corners);
        let axis = |pick: fn(&Point) -> f32| {
            let values = corners.each_ref().map(pick);
            (
                values.into_iter().fold(f32::MAX, f32::min),
                values.into_iter().fold(f32::MIN, f32::max),
            )
        };
        let ((left, right), (top, bottom)) = (axis(|point| point.x), axis(|point| point.y));
        let area = floor([left, top, right, bottom]).intersect(&self.bounds());
        let inverse = place.invert()?;
        // GDI+ は、そのまま写すときだけ、端の画素どうしが重なるように混ぜながら伸縮する。
        let is_blended = matches!(overlay, Overlay::Raster(COPY_SOURCE));
        // 計算の誤差で、端の画素が欠けないようにする。
        const MARGIN: f32 = 1e-4;
        let is_inside = |at: f32| (-MARGIN..1.0 - MARGIN).contains(&at);
        for y in area.top..area.bottom {
            for x in area.left..area.right {
                let mut at = Point::from_xy(x as f32, y as f32);
                inverse.map_point(&mut at);
                if !is_inside(at.x) || !is_inside(at.y) {
                    continue;
                }
                let along = |rate: f32, start: f32, length: f32| {
                    let length = if is_blended { length - 1.0 } else { length };
                    start + rate * length + MARGIN
                };
                let (from_x, from_y) = (along(at.x, from[0], from[2]), along(at.y, from[1], from[3]));
                let color = match source {
                    None => Some(0),
                    Some(source) if is_blended => blended(source, from_x, from_y),
                    Some(source) => source.get(from_x.floor() as i32, from_y.floor() as i32),
                };
                let Some(color) = color else { continue };
                self.change(clip, x, y, |dest| match overlay {
                    Overlay::Raster(code) => {
                        // 塗る色を使わない演算では、塗りがなくてもよい。
                        let ink = if code >> 4 == code & 15 {
                            0
                        } else {
                            ink.color(x, y)?
                        };
                        Some(combine(code, ink, color, dest))
                    }
                    Overlay::Alpha(opacity, has_alpha) => {
                        let scaled = |value: u32| (value * opacity + 127) / 255;
                        let alpha = scaled(if has_alpha { color >> 24 } else { 255 });
                        let channel = |shift: u32| {
                            let rest = (dest >> shift & 0xff) * (255 - alpha);
                            (scaled(color >> shift & 0xff) + (rest + 127) / 255).min(255) << shift
                        };
                        Some(channel(16) | channel(8) | channel(0))
                    }
                    Overlay::Key(key) => (color & 0x00ff_ffff != key).then_some(color),
                });
            }
        }
        Some(())
    }

    /// `at` の 1 画素だけを書く。
    pub fn set(&mut self, clip: &Clip, at: Point, color: u32) {
        self.change(clip, at.x.round() as i32, at.y.round() as i32, |_| Some(color));
    }

    /// `color` は、画素の位置から色を作る。塗らない位置では `None` を返す。
    pub fn shade(&mut self, clip: &Clip, area: Rect, color: impl Fn(i32, i32) -> Option<u32>) {
        let area = area.intersect(&self.bounds());
        for y in area.top..area.bottom {
            for x in area.left..area.right {
                self.change(clip, x, y, |_| color(x, y));
            }
        }
    }
}

/// 周りの 4 画素を混ぜた色。
fn blended(source: &Bitmap, x: f32, y: f32) -> Option<u32> {
    let (left, top) = (x.floor(), y.floor());
    let near = |x: i32, y: i32| source.get(x.min(source.width() - 1), y.min(source.height() - 1));
    let (column, row) = (left as i32, top as i32);
    let rate = |value: f32| (value * 256.0) as u32;
    let (across, down) = (rate(x - left), rate(y - top));
    let mut sums = [0; 4];
    for (color, rate) in [
        (near(column, row)?, (256 - across) * (256 - down)),
        (near(column + 1, row)?, across * (256 - down)),
        (near(column, row + 1)?, (256 - across) * down),
        (near(column + 1, row + 1)?, across * down),
    ] {
        for (sum, part) in sums.iter_mut().zip(color.to_le_bytes()) {
            *sum += u32::from(part) * rate;
        }
    }
    // 最も近い値に丸める。
    Some(u32::from_le_bytes(sums.map(|sum| ((sum + 0x8000) >> 16) as u8)))
}

/// 曲線を折れ線に直す。
fn flattened(path: &Path) -> Vec<Vec<Point>> {
    let mut lines: Vec<Vec<Point>> = Vec::new();
    for segment in path.segments() {
        if let PathSegment::MoveTo(point) = segment {
            lines.push(vec![point]);
            continue;
        }
        let Some(line) = lines.last_mut() else { continue };
        let start = line[line.len() - 1];
        let mut add_curve = |controls: &[Point], at: &dyn Fn(f32) -> Point| {
            let mut length = 0.0;
            let mut last = start;
            for point in controls {
                length += (*point - last).length();
                last = *point;
            }
            let count = (length / 4.0).clamp(4.0, 200.0) as i32;
            line.extend((1..=count).map(|index| at(index as f32 / count as f32)));
        };
        let scaled = |point: Point, rate: f32| Point::from_xy(point.x * rate, point.y * rate);
        match segment {
            PathSegment::QuadTo(control, end) => add_curve(&[control, end], &|t| {
                let u = 1.0 - t;
                scaled(start, u * u) + scaled(control, 2.0 * u * t) + scaled(end, t * t)
            }),
            PathSegment::CubicTo(first, second, end) => add_curve(&[first, second, end], &|t| {
                let u = 1.0 - t;
                scaled(start, u * u * u)
                    + scaled(first, 3.0 * u * u * t)
                    + scaled(second, 3.0 * u * t * t)
                    + scaled(end, t * t * t)
            }),
            PathSegment::Close => {
                let first = line[0];
                line.push(first);
            }
            PathSegment::MoveTo(point) | PathSegment::LineTo(point) => line.push(point),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_colors() {
        let (ink, source, dest) = (0b1100, 0b1010, 0b0110);
        assert_eq!(combine(0x88, ink, source, dest), source & dest);
        assert_eq!(combine(0x5a, ink, source, dest) & 15, ink ^ dest);
        assert_eq!(ink_operation(13), COPY_INK);
        assert_eq!(ink_operation(7), 0x5a);
        assert_eq!(ink_operation(11), 0xaa);
    }
}
