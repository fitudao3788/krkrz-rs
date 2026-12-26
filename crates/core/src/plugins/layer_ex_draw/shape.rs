//! 図形の輪郭。

use krkrz_tjs2::{Call, Error, Result};
use tiny_skia::PathBuilder;

use super::{number, numbers, points, values};

pub type Point = [f32; 2];

pub const SHAPES: [&str; 15] = [
    "drawLine",
    "drawLines",
    "drawPolygon",
    "drawRectangle",
    "drawRectangles",
    "drawEllipse",
    "drawArc",
    "drawPie",
    "drawBezier",
    "drawBeziers",
    "drawCurve",
    "drawCurve2",
    "drawCurve3",
    "drawClosedCurve",
    "drawClosedCurve2",
];

/// 曲線の張りの既定値。
const TENSION: f32 = 0.5;

pub fn add_lines(builder: &mut PathBuilder, points: &[Point], closes: bool) {
    for (index, [x, y]) in points.iter().enumerate() {
        if index == 0 {
            builder.move_to(*x, *y)
        } else {
            builder.line_to(*x, *y)
        }
    }
    if closes && !points.is_empty() {
        builder.close();
    }
}

pub fn rectangle([x, y, width, height]: [f32; 4]) -> [Point; 4] {
    [[x, y], [x + width, y], [x + width, y + height], [x, y + height]]
}

/// すべての点を通る、なめらかな曲線。`segments` 本だけを `first` 番目の点から描く。
fn add_curve(
    builder: &mut PathBuilder,
    points: &[Point],
    tension: f32,
    closes: bool,
    first: usize,
    segments: usize,
) {
    let count = points.len();
    let at = |index: isize| {
        let index = if closes {
            index.rem_euclid(count as isize)
        } else {
            index.clamp(0, count as isize - 1)
        };
        points[index as usize]
    };
    let handle = |index: isize, axis: usize| (at(index + 1)[axis] - at(index - 1)[axis]) * tension / 3.0;
    let last = if closes { count } else { count.saturating_sub(1) };
    if count < 2 || first >= last {
        return;
    }
    builder.move_to(points[first][0], points[first][1]);
    for index in first as isize..(first + segments).min(last) as isize {
        let (from, to) = (at(index), at(index + 1));
        let [x1, y1] = [0, 1].map(|axis| from[axis] + handle(index, axis));
        let [x2, y2] = [0, 1].map(|axis| to[axis] - handle(index + 1, axis));
        builder.cubic_to(x1, y1, x2, y2, to[0], to[1]);
    }
    if closes {
        builder.close();
    }
}

/// 楕円の弧。角度は度単位で、時計回り。
pub fn add_arc(
    builder: &mut PathBuilder,
    [x, y, width, height]: [f32; 4],
    start: f32,
    sweep: f32,
    is_pie: bool,
) {
    let (across, down) = (width / 2.0, height / 2.0);
    let (center_x, center_y) = (x + across, y + down);
    let count = (sweep.abs() / 90.0).ceil().max(1.0) as i32;
    let step = (sweep / count as f32).to_radians();
    let handle = 4.0 / 3.0 * (step / 4.0).tan();
    let mut angle = start.to_radians();
    let at = |angle: f32| (center_x + across * angle.cos(), center_y + down * angle.sin());
    let slope = |angle: f32| (-across * angle.sin() * handle, down * angle.cos() * handle);
    let first = at(angle);
    if is_pie {
        builder.move_to(center_x, center_y);
        builder.line_to(first.0, first.1);
    } else {
        builder.move_to(first.0, first.1);
    }
    for _ in 0..count {
        let (from, out) = (at(angle), slope(angle));
        angle += step;
        let (to, back) = (at(angle), slope(angle));
        builder.cubic_to(
            from.0 + out.0,
            from.1 + out.1,
            to.0 - back.0,
            to.1 - back.1,
            to.0,
            to.1,
        );
    }
    if is_pie {
        builder.close();
    }
}

/// 点の配列で指定する図形を足す。
fn add_from_points(name: &str, call: &Call, start: usize, builder: &mut PathBuilder) -> Result<()> {
    let points = points(call.arg(start))?;
    let option = |index: usize, default: f32| match call.given(start + index) {
        Some(value) => number(value),
        None => Ok(default),
    };
    match name {
        "drawBeziers" => {
            let Some((first, rest)) = points.split_first() else {
                return Ok(());
            };
            if rest.len() % 3 != 0 {
                return Err(Error::message("点の数が正しくありません"));
            }
            builder.move_to(first[0], first[1]);
            for [a, b, c] in rest.as_chunks().0 {
                builder.cubic_to(a[0], a[1], b[0], b[1], c[0], c[1]);
            }
        }
        "drawCurve" | "drawCurve2" => {
            add_curve(builder, &points, option(1, TENSION)?, false, 0, usize::MAX / 2)
        }
        "drawCurve3" => {
            let (first, segments) = (option(1, 0.0)? as usize, option(2, 0.0)? as usize);
            add_curve(builder, &points, option(3, TENSION)?, false, first, segments);
        }
        "drawClosedCurve" | "drawClosedCurve2" => {
            add_curve(builder, &points, option(1, TENSION)?, true, 0, usize::MAX / 2)
        }
        _ => add_lines(builder, &points, name == "drawPolygon"),
    }
    Ok(())
}

/// `Path` と `Layer` に共通する図形。
pub fn add_shape(name: &str, call: &Call, start: usize, builder: &mut PathBuilder) -> Result<()> {
    match name {
        "drawLine" => {
            let [x1, y1, x2, y2] = values(call, start)?;
            add_lines(builder, &[[x1, y1], [x2, y2]], false);
        }
        "drawRectangle" => add_lines(builder, &rectangle(values(call, start)?), true),
        "drawRectangles" => {
            let items = call
                .arg(start)
                .object()?
                .items()
                .map(|items| items.borrow().clone())
                .unwrap_or_default();
            for item in &items {
                add_lines(
                    builder,
                    &rectangle(numbers(item, ["x", "y", "width", "height"])?),
                    true,
                );
            }
        }
        "drawEllipse" => {
            add_arc(builder, values(call, start)?, 0.0, 360.0, false);
            builder.close();
        }
        "drawArc" | "drawPie" => {
            let [begin, sweep] = values(call, start + 4)?;
            add_arc(builder, values(call, start)?, begin, sweep, name == "drawPie");
        }
        "drawBezier" => {
            let [x1, y1, x2, y2, x3, y3, x4, y4] = values(call, start)?;
            builder.move_to(x1, y1);
            builder.cubic_to(x2, y2, x3, y3, x4, y4);
        }
        _ => add_from_points(name, call, start, builder)?,
    }
    Ok(())
}
