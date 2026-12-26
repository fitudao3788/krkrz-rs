//! 1 本の線を、幅の方向に分けた、何本かの平行な線の輪郭。

use tiny_skia::{Path, PathBuilder, PathSegment};

use super::shape::{Point, add_lines};

/// 曲線を近似する線分の数。
const CURVE_STEPS: u8 = 16;

struct Line {
    points: Vec<Point>,
    is_closed: bool,
}

/// `stripes` は、進む向きの左の端を 0、右の端を 1 とした、それぞれの線の始まりと終わり。
pub fn outline(path: &Path, width: f32, miter_limit: f32, stripes: &[[f32; 2]]) -> Option<Path> {
    let mut builder = PathBuilder::new();
    for line in flatten(path) {
        for stripe in stripes {
            let [mut left, mut right] =
                stripe.map(|place| line.shifted((place - 0.5) * width, miter_limit * width / 2.0));
            right.reverse();
            if line.is_closed {
                // 逆向きに回る側が穴になる。
                add_lines(&mut builder, &right, true);
            } else {
                left.append(&mut right);
            }
            add_lines(&mut builder, &left, true);
        }
    }
    builder.finish()
}

/// 曲線を折れ線にする。同じ場所に続く点は除く。
fn flatten(path: &Path) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for segment in path.segments() {
        let controls = match segment {
            PathSegment::MoveTo(start) => {
                lines.push(Line {
                    points: vec![[start.x, start.y]],
                    is_closed: false,
                });
                continue;
            }
            PathSegment::Close => {
                if let Some(line) = lines.last_mut() {
                    line.is_closed = true;
                    if line.points.first() == line.points.last() {
                        line.points.pop();
                    }
                }
                continue;
            }
            PathSegment::LineTo(end) => vec![end],
            PathSegment::QuadTo(middle, end) => vec![middle, end],
            PathSegment::CubicTo(first, second, end) => vec![first, second, end],
        };
        let Some(points) = lines.last_mut().map(|line| &mut line.points) else {
            continue;
        };
        let start = *points.last().expect("始点のある折れ線");
        let controls: Vec<Point> = [start]
            .into_iter()
            .chain(controls.iter().map(|point| [point.x, point.y]))
            .collect();
        let steps = if controls.len() == 2 { 1 } else { CURVE_STEPS };
        for step in 1..=steps {
            let point = on_curve(&controls, f32::from(step) / f32::from(steps));
            if points.last() != Some(&point) {
                points.push(point);
            }
        }
    }
    lines.retain(|line| line.points.len() > 1);
    lines
}

fn on_curve(controls: &[Point], at: f32) -> Point {
    let mut points = controls.to_vec();
    while points.len() > 1 {
        points = points
            .windows(2)
            .map(|pair| [0, 1].map(|axis| pair[0][axis] + (pair[1][axis] - pair[0][axis]) * at))
            .collect();
    }
    points[0]
}

impl Line {
    /// 進む向きの右へ `distance` だけずらした線。角では、元の角から `limit` を超えて離れない。
    fn shifted(&self, distance: f32, limit: f32) -> Vec<Point> {
        let count = self.points.len();
        // 辺に直角で、右を向いた、長さ 1 の向き。
        let side = |index: usize| {
            let (from, to) = (self.points[index % count], self.points[(index + 1) % count]);
            let (x, y) = (to[0] - from[0], to[1] - from[1]);
            let length = x.hypot(y);
            [-y / length, x / length]
        };
        let corner = |index: usize| {
            let before = (self.is_closed || index > 0).then(|| side(index + count - 1));
            let after = (self.is_closed || index + 1 < count).then(|| side(index));
            let (before, after) = (before.or(after), after.or(before));
            let ([x0, y0], [x1, y1]) = (before.unwrap_or_default(), after.unwrap_or_default());
            let (x, y) = (x0 + x1, y0 + y1);
            // 2 つの辺をずらした線が交わるところ。
            let scale = distance * 2.0 / (x * x + y * y).max(f32::EPSILON);
            let shrink = (limit / (x.hypot(y) * scale.abs()).max(f32::EPSILON)).min(1.0);
            let [left, top] = self.points[index];
            [left + x * scale * shrink, top + y * scale * shrink]
        };
        (0..count).map(corner).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corners(path: &Path) -> Vec<[i32; 2]> {
        path.points()
            .iter()
            .map(|point| [point.x.round() as i32, point.y.round() as i32])
            .collect()
    }

    #[test]
    fn splits_lines() {
        let mut builder = PathBuilder::new();
        add_lines(&mut builder, &[[0.0, 10.0], [20.0, 10.0]], false);
        let path = builder.finish().unwrap();
        let outline = outline(&path, 8.0, 10.0, &[[0.0, 0.25], [0.5, 1.0]]).unwrap();
        assert_eq!(
            corners(&outline),
            [
                [0, 6],
                [20, 6],
                [20, 8],
                [0, 8],
                [0, 10],
                [20, 10],
                [20, 14],
                [0, 14]
            ]
        );
    }

    #[test]
    fn joins_corners() {
        let mut builder = PathBuilder::new();
        let square = [[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]];
        add_lines(&mut builder, &square, true);
        let path = builder.finish().unwrap();
        let outline = outline(&path, 8.0, 10.0, &[[0.0, 1.0]]).unwrap();
        assert_eq!(
            corners(&outline),
            [
                [4, 16],
                [16, 16],
                [16, 4],
                [4, 4],
                [-4, -4],
                [24, -4],
                [24, 24],
                [-4, 24]
            ]
        );
    }
}
