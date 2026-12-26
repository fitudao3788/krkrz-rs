//! レイヤーごとの変形と記録、図形を塗る処理。

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use krkrz_graphics::{Bitmap, Mask, Rect};
use krkrz_tjs2::{Call, Native, Object, Result, Value};
use tiny_skia::{FillRule, Path, Transform};

use super::{brush::Brush, metafile, new_area, numbers, pen::Pen};
use crate::{engine::engine, native::layer::Layer};

#[derive(Clone)]
pub struct Paint {
    pub brush: Brush,
    /// なければ塗りつぶす。
    pub pen: Option<Pen>,
    pub offset: (f32, f32),
}

/// 描いたもの。変形を変えて描き直せるように残す。
#[derive(Clone)]
pub enum Command {
    Clear(u32),
    Shape {
        path: Path,
        paints: Vec<Paint>,
        rule: FillRule,
        transform: Transform,
    },
    Image {
        image: Bitmap,
        from: Rect,
        corners: [(f64, f64); 3],
        transform: Transform,
    },
}

pub struct Canvas {
    transform: Cell<Transform>,
    view: Cell<Transform>,
    pub smoothing: Cell<i64>,
    pub text_hint: Cell<i64>,
    pub updates: Cell<bool>,
    record: RefCell<Option<Vec<Command>>>,
}

impl Native for Canvas {}

/// `SmoothingModeAntiAlias` と `TextRenderingHintAntiAlias`
const ANTI_ALIAS: i64 = 4;

impl Default for Canvas {
    fn default() -> Self {
        Self {
            transform: Cell::new(Transform::identity()),
            view: Cell::new(Transform::identity()),
            smoothing: Cell::new(ANTI_ALIAS),
            text_hint: Cell::new(ANTI_ALIAS),
            updates: Cell::new(true),
            record: RefCell::default(),
        }
    }
}

/// `GdiPlus.Matrix` のオブジェクトか、6 個の数値。
fn matrix(value: &Value) -> Result<Transform> {
    let object = value.object()?;
    let elements = object.slot(&"elements".into()).unwrap_or_else(|| value.clone());
    let [a, b, c, d, e, f] = numbers(&elements, ["m11", "m12", "m21", "m22", "dx", "dy"])?;
    Ok(Transform::from_row(a, b, c, d, e, f))
}

pub fn floor(area: [f32; 4]) -> Rect {
    let [left, top, right, bottom] = area;
    Rect {
        left: left.floor() as i32,
        top: top.floor() as i32,
        right: right.ceil() as i32,
        bottom: bottom.ceil() as i32,
    }
}

/// 塗ると色が変わる画素の範囲。画素の中心は整数の座標にある。
pub fn touched(edges: [f32; 4]) -> Rect {
    floor(edges.map(|edge| edge + 0.5))
}

fn union(last: [f32; 4], area: [f32; 4]) -> [f32; 4] {
    [
        last[0].min(area[0]),
        last[1].min(area[1]),
        last[2].max(area[2]),
        last[3].max(area[3]),
    ]
}

/// 輪郭の内側の濃さ。画素の中心は整数の座標にある。
pub fn coverage(path: &Path, area: Rect, rule: FillRule, is_smooth: bool) -> Option<Mask> {
    // なめらかにしないときは、左と上の縁に中心が乗る画素も含める。
    let center = if is_smooth { 0.5 } else { 0.5 - 1.0 / 64.0 };
    let mut mask = tiny_skia::Mask::new(area.width() as u32, area.height() as u32)?;
    mask.fill_path(
        path,
        rule,
        is_smooth,
        Transform::from_translate(center - area.left as f32, center - area.top as f32),
    );
    Some(Mask::from_pixels(area.width(), area.height(), mask.take()))
}

/// 濃さが `level` の色を重ねる。不透明な色は、値を変えずにそのまま置く。
fn over(dest: u32, color: u32, level: u32) -> u32 {
    let alpha = (color >> 24) * level;
    if alpha == 0 {
        return dest;
    }
    let rest = (dest >> 24) * (255 * 255 - alpha) / 255;
    let total = alpha + rest;
    let mix = |shift: u32| {
        (((color >> shift & 0xff) * alpha + (dest >> shift & 0xff) * rest + total / 2) / total) << shift
    };
    ((total + 127) / 255) << 24 | mix(16) | mix(8) | mix(0)
}

/// 1 つの塗りを描き、描いた範囲を返す。
pub fn draw_paint(
    image: &mut Bitmap,
    clip: Rect,
    path: &Path,
    paint: &Paint,
    rule: FillRule,
    transform: Transform,
    is_smooth: bool,
) -> Option<[f32; 4]> {
    let transform = transform.pre_translate(paint.offset.0, paint.offset.1);
    let interior = path.clone().transform(transform)?;
    let outline = match &paint.pen {
        Some(pen) => pen.outline(path)?.transform(transform)?,
        None => interior.clone(),
    };
    let bounds = outline.bounds();
    let edges = [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()];
    let area = touched(edges).intersect(&clip);
    if area.is_empty() {
        return Some(edges);
    }
    let own_rule = if paint.pen.is_some() {
        FillRule::Winding
    } else {
        rule
    };
    let mut shape = coverage(&outline, area, own_rule, is_smooth)?;
    if paint.pen.as_ref().is_some_and(|pen| pen.is_inset) {
        let inside = coverage(&interior, area, rule, is_smooth)?;
        let multiply =
            |level: &mut u8, inside: &u8| *level = (u32::from(*level) * u32::from(*inside) / 255) as u8;
        shape
            .pixels_mut()
            .iter_mut()
            .zip(inside.pixels())
            .for_each(|(level, inside)| multiply(level, inside));
    }
    let inverse = transform.invert()?;
    image.for_each_row(area, |y, line| {
        let levels = shape.row(y - area.top);
        for (column, (dest, level)) in line
            .iter_mut()
            .zip(levels)
            .enumerate()
            .filter(|(_, (_, level))| **level != 0)
        {
            let pixel = [area.left + column as i32, y];
            let mut at = tiny_skia::Point::from_xy(pixel[0] as f32, y as f32);
            inverse.map_point(&mut at);
            *dest = over(*dest, paint.brush.color([at.x, at.y], pixel), u32::from(*level));
        }
    });
    Some(edges)
}

/// 周りの 4 画素を混ぜた色。画像の外は透明とみなす。
fn sample(source: &Bitmap, x: f64, y: f64) -> u32 {
    let (left, top) = (x.floor(), y.floor());
    let (right_rate, bottom_rate) = (x - left, y - top);
    let mut alpha = 0.0;
    let mut color = [0.0; 3];
    for (down, row_rate) in [(0, 1.0 - bottom_rate), (1, bottom_rate)] {
        for (across, column_rate) in [(0, 1.0 - right_rate), (1, right_rate)] {
            let rate = row_rate * column_rate;
            if rate == 0.0 {
                continue;
            }
            let pixel = source.get(left as i32 + across, top as i32 + down).unwrap_or(0);
            let [blue, green, red, own_alpha] = pixel.to_le_bytes().map(f64::from);
            alpha += own_alpha * rate;
            for (sum, value) in color.iter_mut().zip([blue, green, red]) {
                *sum += value * own_alpha * rate;
            }
        }
    }
    if alpha == 0.0 {
        return 0;
    }
    let [blue, green, red] = color.map(|sum| (sum / alpha).round() as u8);
    u32::from_le_bytes([blue, green, red, alpha.round() as u8])
}

/// `from` の部分を、`corners` (左上、右上、左下) を頂点とする平行四辺形に描く。
/// GDI+ と同じく、画素の中心を整数の座標とみなす。
fn draw_picture(image: &mut Bitmap, clip: Rect, source: &Bitmap, from: Rect, corners: [(f64, f64); 3]) {
    let [(x, y), right, below] = corners;
    let (width, height) = (f64::from(from.width()), f64::from(from.height()));
    let across = ((right.0 - x) / width, (right.1 - y) / width);
    let down = ((below.0 - x) / height, (below.1 - y) / height);
    let area = across.0 * down.1 - across.1 * down.0;
    if area == 0.0 || !area.is_finite() {
        return;
    }
    let edges = [
        (x, y),
        right,
        below,
        (right.0 + below.0 - x, right.1 + below.1 - y),
    ]
    .map(|(x, y)| [x as f32, y as f32, x as f32, y as f32]);
    let bounds = edges.into_iter().reduce(union).unwrap_or_default();
    let target = floor(bounds).intersect(&clip).intersect(&image.bounds());
    /// 計算の誤差で、端の画素が欠けないようにする。
    const MARGIN: f64 = 1e-4;
    image.for_each_row(target, |row, line| {
        for (dest, column) in line.iter_mut().zip(target.left..) {
            let (dx, dy) = (f64::from(column) - x, f64::from(row) - y);
            let at_x = (dx * down.1 - dy * down.0) / area;
            let at_y = (dy * across.0 - dx * across.1) / area;
            let is_inside = |at: f64, length: f64| at > -MARGIN && at < length - MARGIN;
            if !is_inside(at_x, width) || !is_inside(at_y, height) {
                continue;
            }
            // 整数に近ければ、混ぜずにその画素を使う。
            let [at_x, at_y] = [at_x, at_y].map(|at| {
                if (at - at.round()).abs() < MARGIN {
                    at.round()
                } else {
                    at
                }
            });
            let color = sample(source, at_x + f64::from(from.left), at_y + f64::from(from.top));
            *dest = over(*dest, color, 255);
        }
    });
}

impl Command {
    /// `view` で変形して描き、描いた範囲を返す。
    pub fn draw(&self, image: &mut Bitmap, clip: Rect, view: Transform, is_smooth: bool) -> Option<[f32; 4]> {
        match self {
            Self::Clear(color) => {
                image.fill(image.bounds(), *color);
                None
            }
            Self::Shape {
                path,
                paints,
                rule,
                transform,
            } => {
                let transform = transform.post_concat(view);
                paints
                    .iter()
                    .filter_map(|paint| draw_paint(image, clip, path, paint, *rule, transform, is_smooth))
                    .reduce(union)
            }
            Self::Image {
                image: source,
                from,
                corners,
                transform,
            } => {
                let transform = transform.post_concat(view);
                let corners = corners.map(|(x, y)| {
                    let mut point = tiny_skia::Point::from_xy(x as f32, y as f32);
                    transform.map_point(&mut point);
                    (f64::from(point.x), f64::from(point.y))
                });
                draw_picture(image, clip, source, *from, corners);
                let [(x0, y0), (x1, y1), (x2, y2)] = corners;
                [(x0, y0), (x1, y1), (x2, y2), (x1 + x2 - x0, y1 + y2 - y0)]
                    .map(|(x, y)| [x as f32, y as f32, x as f32, y as f32])
                    .into_iter()
                    .reduce(union)
            }
        }
    }
}

impl Canvas {
    /// レイヤーに結びついている状態。なければ作る。
    pub fn of(call: &Call) -> Result<Rc<Self>> {
        let this: &Object = call.this()?;
        Ok(this.native::<Self>().unwrap_or_else(|| {
            let canvas = Rc::new(Self::default());
            this.attach(canvas.clone());
            canvas
        }))
    }

    fn run(&self, layer: &Layer, command: &Command) -> Result<Option<[f32; 4]>> {
        let is_smooth = !matches!(self.smoothing.get(), 0 | 1 | 3);
        let mut drawn = None;
        layer.edit_image(|image, clip| {
            drawn = command.draw(image, clip, self.view.get(), is_smooth);
            match command {
                Command::Clear(_) => image.bounds(),
                _ => floor(drawn.unwrap_or_default()).intersect(&clip),
            }
        })?;
        Ok(drawn)
    }

    /// 描いて、描いた範囲を `RectF` で返す。
    fn draw(&self, layer: &Layer, command: Command) -> Result<Value> {
        let [left, top, right, bottom] = self.run(layer, &command)?.unwrap_or_default();
        if let Some(record) = self.record.borrow_mut().as_mut() {
            if matches!(command, Command::Clear(_)) {
                record.clear();
            }
            record.push(command);
        }
        new_area("RectF", &[left, top, right - left, bottom - top])
    }

    pub fn clear(&self, layer: &Layer, color: u32) -> Result<Value> {
        self.draw(layer, Command::Clear(color))?;
        Ok(Value::Void)
    }

    pub fn draw_path(
        &self,
        layer: &Layer,
        paints: Vec<Paint>,
        path: Option<Path>,
        rule: FillRule,
    ) -> Result<Value> {
        let Some(path) = path else {
            return new_area("RectF", &[0.0; 4]);
        };
        self.draw(
            layer,
            Command::Shape {
                path,
                paints,
                rule,
                transform: self.transform.get(),
            },
        )
    }

    pub fn draw_image(
        &self,
        layer: &Layer,
        image: Bitmap,
        from: Rect,
        corners: [(f64, f64); 3],
    ) -> Result<Value> {
        self.draw(
            layer,
            Command::Image {
                image,
                from,
                corners,
                transform: self.transform.get(),
            },
        )
    }

    pub fn is_recording(&self) -> bool {
        self.record.borrow().is_some()
    }

    pub fn set_recording(&self, enabled: bool) {
        let mut record = self.record.borrow_mut();
        *record = if enabled {
            Some(record.take().unwrap_or_default())
        } else {
            None
        };
    }

    /// 記録していなければ偽を返す。
    pub fn save_record(&self, name: &str) -> Result<bool> {
        let record = self.record.borrow();
        let Some(commands) = record.as_ref() else {
            return Ok(false);
        };
        let bytes = metafile::encode(commands)?;
        engine().storage.borrow_mut().write(name, &bytes)?;
        Ok(true)
    }

    /// 読み込んだものを、記録したものとして描く。
    pub fn load_record(&self, layer: &Layer, name: &str) -> Result<bool> {
        let bytes = engine().storage.borrow_mut().read(name)?;
        let Some(commands) = metafile::decode(&bytes) else {
            return Ok(false);
        };
        self.record.replace(Some(commands));
        self.redraw(layer)
    }

    /// 記録したものを、今の表示の変形で描き直す。
    pub fn redraw(&self, layer: &Layer) -> Result<bool> {
        let Some(commands) = self.record.borrow().clone() else {
            return Ok(false);
        };
        self.run(layer, &Command::Clear(0))?;
        for command in &commands {
            self.run(layer, command)?;
        }
        Ok(true)
    }

    /// `setTransform` や `rotateViewTransform` などの処理。
    pub fn change_transform(&self, call: &Call, name: &str) -> Result<()> {
        let is_view = name.contains("View");
        let target = if is_view { &self.view } else { &self.transform };
        let value = |index: usize| call.get::<f64>(index).map(|value| value as f32);
        let changed = match name.trim_end_matches("Transform").trim_end_matches("View") {
            "set" => matrix(call.arg(0))?,
            "rotate" => target.get().post_rotate(value(0)?),
            "scale" => target.get().post_scale(value(0)?, value(1)?),
            "translate" => target.get().post_translate(value(0)?, value(1)?),
            _ => Transform::identity(),
        };
        target.set(changed);
        if is_view {
            self.redraw(&*call.native::<Layer>()?)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 期待する値は、Windows の GDI+ で測ったもの。
    #[test]
    fn enlarges_like_gdi_plus() {
        let pixels = [0, 80, 160, 240].map(|level: u32| 0xff00_0000 | level);
        let source = Bitmap::from_pixels(4, 1, pixels.to_vec());
        let mut image = Bitmap::new(20, 1, 0);
        let bounds = image.bounds();
        let corners = [(3.0, 0.0), (19.0, 0.0), (3.0, 1.0)];
        draw_picture(&mut image, bounds, &source, source.bounds(), corners);
        let found: Vec<_> = (2..19)
            .map(|x| image.get(x, 0).unwrap())
            .map(|color| (color >> 24, color & 0xff))
            .collect();
        assert_eq!(found[..3], [(0, 0), (255, 0), (255, 20)]);
        assert_eq!(found[13..], [(255, 240), (191, 240), (128, 240), (64, 240)]);
    }

    #[test]
    fn keeps_opaque_colors() {
        assert_eq!(over(0xff12_3456, 0xff00_80ff, 255), 0xff00_80ff);
        assert_eq!(over(0, 0x8000_80ff, 255), 0x8000_80ff);
        assert_eq!(over(0xff00_0000, 0xffff_ffff, 128), 0xff80_8080);
        assert_eq!(over(0xff12_3456, 0x00ff_ffff, 255), 0xff12_3456);
    }
}
