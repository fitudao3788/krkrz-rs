//! 平行四辺形への変形。

use std::{
    cell::RefCell,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{
    Bitmap, Blend, Method, Rect,
    blend::{blend_row, mix_all},
    simd,
};

/// `x' = a x + c y + tx`、`y' = b x + d y + ty`
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Matrix {
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    pub fn map(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.c * y + self.tx,
            self.b * x + self.d * y + self.ty,
        )
    }

    /// 大きさ `width`×`height` の画像の、左上、右上、左下が移る先。
    pub fn corners(&self, width: i32, height: i32) -> [(f64, f64); 3] {
        let (right, bottom) = (f64::from(width) - 0.5, f64::from(height) - 0.5);
        [
            self.map(-0.5, -0.5),
            self.map(right, -0.5),
            self.map(-0.5, bottom),
        ]
    }
}

/// 固定小数点 (16.16) で表した、転送元の座標と 1 画素ごとの増分。
#[derive(Default)]
struct Span {
    x: i64,
    y: i64,
    step_x: i64,
    step_y: i64,
}

impl Span {
    fn at(&self, index: i64) -> (i64, i64) {
        (self.x + self.step_x * index, self.y + self.step_y * index)
    }
}

const HALF: i64 = 32768;

/// スレッドごとに使い回す場所。
#[derive(Default)]
pub(crate) struct Scratch {
    pub colors: Vec<u32>,
    pub rows: LevelRows,
}

thread_local!(pub(crate) static SCRATCH: RefCell<Scratch> = RefCell::default());

/// 横に補間するときの、行の中での動き。どの行でも同じになる。
#[derive(Default)]
struct Track {
    x: i64,
    step: i64,
    /// 補間に使う列の範囲。
    left: i32,
    right: i32,
    length: usize,
    /// 端の画素を補わなくてよい範囲。
    inner: Range<usize>,
    steps: Option<simd::RowSteps>,
}

impl Track {
    fn new(x: i64, step: i64, limit: &Rect, length: usize) -> Self {
        let (left, right) = (limit.left, limit.right);
        let inner = inner_range(0, length, |index| {
            let x = (x + step * index) >> 16;
            x >= i64::from(left) && x < i64::from(right) - 1
        });
        let steps = i32::try_from(step)
            .ok()
            .filter(|_| right < 0x8000 && !inner.is_empty())
            .map(|small| {
                let start = x + step * inner.start as i64;
                simd::RowSteps::new(start as i32, small, inner.len())
            });
        Self {
            x,
            step,
            left,
            right,
            length,
            inner,
            steps,
        }
    }

    fn is_same(&self, x: i64, step: i64, limit: &Rect, length: usize) -> bool {
        (self.x, self.step, self.left, self.right, self.length) == (x, step, limit.left, limit.right, length)
    }

    /// 1 つの行を、横にだけ滑らかに補間する。範囲の外は、端の色が続くものとする。
    fn interpolate(&self, row: &[u32], out: &mut [u32]) {
        let (left, last) = (i64::from(self.left), i64::from(self.right) - 1);
        let at = |index: usize| {
            let x = self.x + self.step * index as i64;
            let column = |x: i64| x.clamp(left, last) as usize;
            mix_all(row[column(x >> 16)], row[column((x >> 16) + 1)], ratio(x))
        };
        let mut done = self.inner.start;
        if let Some(steps) = &self.steps {
            // SAFETY: `inner` では、右隣の画素も行の中にある。
            done += unsafe { simd::sample_row(row, steps, &mut out[self.inner.clone()]) };
        }
        for index in (0..self.inner.start).chain(done..out.len()) {
            out[index] = at(index);
        }
    }
}

/// 横に補間し終えた、元の画像の行。拡大では、同じ行を何度も使う。
#[derive(Default)]
pub(crate) struct LevelRows {
    draw: u64,
    track: Track,
    /// 元の行の番号と色。番号の偶数と奇数で場所を分ける。
    rows: [(Option<i32>, Vec<u32>); 2],
}

impl LevelRows {
    /// 違う描画で補間した行は使えない。
    fn start_draw(&mut self, draw: u64) {
        if self.draw != draw {
            self.draw = draw;
            self.forget();
        }
    }

    fn forget(&mut self) {
        self.rows.iter_mut().for_each(|(row, _)| *row = None);
    }

    fn prepare(&mut self, row: i32, source: &Bitmap) {
        let (kept, colors) = &mut self.rows[(row & 1) as usize];
        if *kept != Some(row) {
            colors.resize(self.track.length, 0);
            self.track.interpolate(source.row(row), colors);
            *kept = Some(row);
        }
    }

    fn colors(&self, row: i32) -> &[u32] {
        &self.rows[(row & 1) as usize].1
    }
}

/// 16.16 の固定小数点の端数を、0 から 256 の割合にする。
fn ratio(value: i64) -> u32 {
    let ratio = (value & 0xffff) as u32 >> 8;
    ratio + (ratio >> 7)
}

/// 転送元の外にはみ出した画素は `limit` の端の色で補う。
pub(crate) fn bilinear(source: &Bitmap, limit: &Rect, x: i64, y: i64) -> u32 {
    let column = |x: i64| x.clamp(i64::from(limit.left), i64::from(limit.right) - 1) as usize;
    let row = |y: i64| source.row(y.clamp(i64::from(limit.top), i64::from(limit.bottom) - 1) as i32);
    let (left, right) = (column(x >> 16), column((x >> 16) + 1));
    let (upper, lower) = (row(y >> 16), row((y >> 16) + 1));
    let ratio_x = ratio(x);
    mix_all(
        mix_all(upper[left], upper[right], ratio_x),
        mix_all(lower[left], lower[right], ratio_x),
        ratio(y),
    )
}

pub struct Affine {
    /// 左上、右上、左下が移る先。
    pub corners: [(f64, f64); 3],
    pub is_smooth: bool,
    /// 補間のときに、`source_area` の外の画素も使う。
    pub beyond_area: bool,
    /// 画像が来ない部分を塗る色。
    pub clear: Option<u32>,
}

/// `source` の `source_area` を、転送先の平行四辺形に置いたもの。
struct Placement {
    /// ほかの描画と区別する番号。
    id: u64,
    /// 転送先で、画像が来る行と列の範囲。
    area: Rect,
    source: Bitmap,
    source_area: Rect,
    /// 補間に使う画素の範囲。
    limit: Rect,
    is_smooth: bool,
    /// 左上が移る先。
    origin: (f64, f64),
    /// 転送先で右や下に 1 画素進んだときの、転送元での動き。
    along: (f64, f64),
    per_line: (f64, f64),
}

impl Placement {
    fn new(clip: Rect, source: &Bitmap, source_area: Rect, affine: &Affine) -> Option<Self> {
        let source_area = source_area.intersect(&source.bounds());
        if source_area.is_empty() {
            return None;
        }
        let [origin, right, lower] = affine.corners;
        let (across, down) = (
            (right.0 - origin.0, right.1 - origin.1),
            (lower.0 - origin.0, lower.1 - origin.1),
        );
        let determinant = across.0 * down.1 - across.1 * down.0;
        if determinant.abs() < 1e-9 || !determinant.is_finite() {
            return None;
        }
        let corners = [origin, right, lower, (right.0 + down.0, right.1 + down.1)];
        let bound = |pick: fn(&(f64, f64)) -> f64| {
            let values = corners.iter().map(pick);
            (
                values.clone().fold(f64::MAX, f64::min),
                values.fold(f64::MIN, f64::max),
            )
        };
        let ((min_x, max_x), (min_y, max_y)) = (bound(|corner| corner.0), bound(|corner| corner.1));
        let limit = |value: f64| value.clamp(-1e9, 1e9) as i32;
        let area = Rect {
            left: limit(min_x.ceil()),
            top: limit(min_y.ceil()),
            right: limit(max_x.ceil()),
            bottom: limit(max_y.ceil()),
        }
        .intersect(&clip);
        if area.is_empty() {
            return None;
        }
        static PLACEMENTS: AtomicU64 = AtomicU64::new(1);
        let (width, height) = (f64::from(source_area.width()), f64::from(source_area.height()));
        Some(Self {
            id: PLACEMENTS.fetch_add(1, Ordering::Relaxed),
            area,
            source: source.clone(),
            source_area,
            limit: if affine.beyond_area {
                source.bounds()
            } else {
                source_area
            },
            is_smooth: affine.is_smooth,
            origin,
            along: (down.1 / determinant * width, -across.1 / determinant * height),
            per_line: (-down.0 / determinant * width, across.0 / determinant * height),
        })
    }

    /// `y` の行での、`area` の左端から始まる転送元の動きと、画像が来る列。
    fn line(&self, y: i32) -> (Span, Range<i32>) {
        let (left, top) = (self.area.left, self.area.top);
        if y < top || y >= self.area.bottom {
            return (Span::default(), left..left);
        }
        let fixed = |value: f64| (value * 65536.0).round() as i64;
        let from_origin = (f64::from(left) - self.origin.0, f64::from(y) - self.origin.1);
        let start = |along: f64, per_line: f64, edge: i32| {
            fixed(from_origin.0 * along + from_origin.1 * per_line + f64::from(edge) - 0.5)
        };
        let span = Span {
            x: start(self.along.0, self.per_line.0, self.source_area.left),
            y: start(self.along.1, self.per_line.1, self.source_area.top),
            step_x: fixed(self.along.0),
            step_y: fixed(self.along.1),
        };
        let covered = covered_range(&span, &self.source_area, i64::from(self.area.width()));
        (span, left + covered.start as i32..left + covered.end as i32)
    }

    /// `left` の列からの色を並べる。どの列も、`line` の返した範囲にあること。
    fn colors(&self, span: &Span, left: i32, rows: &mut LevelRows, out: &mut [u32]) {
        let first = (left - self.area.left) as usize;
        match (self.is_smooth, span.step_y) {
            (false, _) => pick_nearest(span, first, &self.source, out),
            (true, 0) => {
                rows.start_draw(self.id);
                sample_level(span, first, &self.source, &self.limit, rows, out);
            }
            (true, _) => sample(span, first, &self.source, &self.limit, out),
        }
    }
}

/// 全体を変形した画像で置き換えたもの。使うときまで、行ごとの計算を後回しにできる。
#[derive(Clone)]
pub struct Transformed {
    bounds: Rect,
    placement: Option<Arc<Placement>>,
    clear: u32,
}

impl Transformed {
    /// `bounds` は転送先の全体。画像が来ない部分は `clear` で塗る。
    pub fn new(bounds: Rect, source: &Bitmap, source_area: Rect, affine: &Affine, clear: u32) -> Self {
        Self {
            bounds,
            placement: Placement::new(bounds, source, source_area, affine).map(Arc::new),
            clear,
        }
    }

    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// `y` の行の、`left` の列から並べる。
    pub(crate) fn draw_line(&self, y: i32, left: i32, out: &mut [u32], rows: &mut LevelRows) {
        let Some(placement) = &self.placement else {
            return out.fill(self.clear);
        };
        let (span, covered) = placement.line(y);
        let column = |x: i32| (x - left).clamp(0, out.len() as i32) as usize;
        let (start, end) = (column(covered.start), column(covered.end));
        out[..start].fill(self.clear);
        out[end..].fill(self.clear);
        if start < end {
            placement.colors(&span, left + start as i32, rows, &mut out[start..end]);
        }
    }

    /// 1 つの画素だけを求める。
    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        self.bounds.contains(x, y).then(|| {
            let mut color = [0];
            self.draw_line(y, x, &mut color, &mut LevelRows::default());
            color[0]
        })
    }

    /// 転送先のすべての画素を書き換える。
    pub fn draw(&self, target: &mut Bitmap) {
        target.for_each_row(target.bounds(), |y, line| {
            SCRATCH.with_borrow_mut(|scratch| self.draw_line(y, 0, line, &mut scratch.rows));
        });
    }
}

impl Bitmap {
    /// 描いた範囲を返す。
    pub fn draw_affine(
        &mut self,
        clip: Rect,
        source: &Bitmap,
        source_area: Rect,
        affine: &Affine,
        blend: Blend,
    ) -> Rect {
        let clip = clip.intersect(&self.bounds());
        if clip.is_empty() {
            return Rect::default();
        }
        let placement = Placement::new(clip, source, source_area, affine);
        let drawn = placement.as_ref().map(|placement| placement.area);
        if let Some(color) = affine.clear {
            self.for_each_row(clip, |y, line| {
                let covered = placement.as_ref().map_or(0..0, |placement| placement.line(y).1);
                let (start, end) = if covered.is_empty() {
                    (line.len(), line.len())
                } else {
                    (
                        (covered.start - clip.left) as usize,
                        (covered.end - clip.left) as usize,
                    )
                };
                let (before, rest) = line.split_at_mut(start);
                for part in [before, &mut rest[end - start..]] {
                    if blend.hold_alpha {
                        part.iter_mut()
                            .for_each(|pixel| *pixel = *pixel & 0xff00_0000 | color & 0x00ff_ffff);
                    } else {
                        part.fill(color);
                    }
                }
            });
        }
        if let Some(placement) = placement {
            self.for_each_row(placement.area, |y, line| {
                let (span, covered) = placement.line(y);
                if covered.is_empty() {
                    return;
                }
                let column = |x: i32| (x - placement.area.left) as usize;
                let line = &mut line[column(covered.start)..column(covered.end)];
                SCRATCH.with_borrow_mut(|Scratch { colors, rows }| {
                    if blend.is_plain_copy() {
                        return placement.colors(&span, covered.start, rows, line);
                    }
                    if colors.len() < line.len() {
                        colors.resize(line.len(), 0);
                    }
                    let colors = &mut colors[..line.len()];
                    placement.colors(&span, covered.start, rows, colors);
                    blend_row(line, colors, blend);
                });
            });
        }
        if affine.clear.is_some() {
            clip
        } else {
            drawn.unwrap_or_default()
        }
    }
}

/// 四捨五入した転送元の座標が `area` に入る範囲。
fn covered_range(span: &Span, area: &Rect, length: i64) -> Range<i64> {
    let (mut start, mut end) = (0, length);
    let axes = [
        (span.x, span.step_x, area.left, area.right),
        (span.y, span.step_y, area.top, area.bottom),
    ];
    for (position, step, low, high) in axes {
        let position = position + HALF;
        let (low, high) = (i64::from(low) << 16, i64::from(high) << 16);
        // low <= position + step * index < high
        let ceil_div = |a: i64, b: i64| -((-a).div_euclid(b));
        if step == 0 {
            if position < low || position >= high {
                return 0..0;
            }
        } else if step > 0 {
            start = start.max(ceil_div(low - position, step));
            end = end.min(ceil_div(high - position, step));
        } else {
            start = start.max((position - high).div_euclid(-step) + 1);
            end = end.min((position - low).div_euclid(-step) + 1);
        }
    }
    if start < end { start..end } else { 0..0 }
}

/// 最も近い画素を並べる。
fn pick_nearest(span: &Span, first: usize, source: &Bitmap, out: &mut [u32]) {
    let places = out.iter_mut().zip(first as i64..);
    if span.step_y == 0 {
        let row = source.row(((span.y + HALF) >> 16) as i32);
        places.for_each(|(out, index)| *out = row[((span.at(index).0 + HALF) >> 16) as usize]);
    } else {
        let (pixels, width) = (source.pixels(), source.width() as usize);
        places.for_each(|(out, index)| {
            let (x, y) = span.at(index);
            *out = pixels[((y + HALF) >> 16) as usize * width + ((x + HALF) >> 16) as usize];
        });
    }
}

/// `out` の中で、`is_inside` を満たす範囲。端だけを調べる。
fn inner_range(first: usize, length: usize, is_inside: impl Fn(i64) -> bool) -> Range<usize> {
    let is_inside = |index: &usize| is_inside((first + index) as i64);
    let start = (0..length).find(is_inside).unwrap_or(length);
    let end = (start..length)
        .rev()
        .find(is_inside)
        .map_or(start, |last| last + 1);
    start..end
}

/// 元の画像の行に沿った並びを、滑らかに求める。
fn sample_level(
    span: &Span,
    first: usize,
    source: &Bitmap,
    limit: &Rect,
    rows: &mut LevelRows,
    out: &mut [u32],
) {
    let x = span.at(first as i64).0;
    if !rows.track.is_same(x, span.step_x, limit, out.len()) {
        rows.track = Track::new(x, span.step_x, limit, out.len());
        rows.forget();
    }
    let row = |y: i64| y.clamp(i64::from(limit.top), i64::from(limit.bottom) - 1) as i32;
    let (upper, lower) = (row(span.y >> 16), row((span.y >> 16) + 1));
    for row in [upper, lower] {
        rows.prepare(row, source);
    }
    let (upper, lower) = (rows.colors(upper), rows.colors(lower));
    let ratio = ratio(span.y);
    let done = simd::mix_rows(upper, lower, ratio, out);
    for ((out, upper), lower) in out[done..].iter_mut().zip(&upper[done..]).zip(&lower[done..]) {
        *out = mix_all(*upper, *lower, ratio);
    }
}

/// 元の画像を斜めにたどって、滑らかに求める。
fn sample(span: &Span, first: usize, source: &Bitmap, limit: &Rect, out: &mut [u32]) {
    // 端の画素だけ、はみ出しを調べながら処理する。
    let inner = inner_range(first, out.len(), |index| {
        let (x, y) = span.at(index);
        let (x, y) = (x >> 16, y >> 16);
        x >= i64::from(limit.left)
            && x + 1 < i64::from(limit.right)
            && y >= i64::from(limit.top)
            && y + 1 < i64::from(limit.bottom)
    });
    let mut done = inner.start;
    if !inner.is_empty() && source.width().max(source.height()) < 0x8000 {
        let (x, y) = span.at((first + inner.start) as i64);
        let small = |step: i64| i32::try_from(step).ok();
        if let (Some(step_x), Some(step_y)) = (small(span.step_x), small(span.step_y)) {
            let walk = simd::Walk {
                x: x as i32,
                y: y as i32,
                step_x,
                step_y,
            };
            // SAFETY: `inner` では、周りの 4 画素が画像の内側にある。
            done += unsafe { simd::sample_walk(source, walk, &mut out[inner.clone()]) };
        }
    }
    for index in (0..inner.start).chain(done..out.len()) {
        let (x, y) = span.at((first + index) as i64);
        out[index] = bilinear(source, limit, x, y);
    }
}

/// 滑らかに変形できる合成方法か。原作では、これ以外は最も近い画素を使う。
pub fn can_smooth(blend: &Blend) -> bool {
    matches!(blend.method, Method::Copy | Method::AddAlpha) && !blend.hold_alpha
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(width: i32, height: i32) -> Bitmap {
        Bitmap::from_pixels(
            width,
            height,
            (0..width * height).map(|index| index as u32).collect(),
        )
    }

    fn draw(matrix: Matrix, size: (i32, i32), clear: Option<u32>) -> (Bitmap, Rect) {
        let source = numbered(4, 3);
        let mut dest = Bitmap::new(size.0, size.1, 99);
        let affine = Affine {
            corners: matrix.corners(4, 3),
            is_smooth: false,
            beyond_area: false,
            clear,
        };
        let area = dest.draw_affine(dest.bounds(), &source, source.bounds(), &affine, Blend::COPY);
        (dest, area)
    }

    #[test]
    fn moves_by_whole_pixels() {
        let (dest, area) = draw(
            Matrix {
                tx: 1.0,
                ty: 2.0,
                ..Matrix::IDENTITY
            },
            (6, 6),
            None,
        );
        assert_eq!(area, Rect::new(1, 2, 4, 3));
        assert_eq!(dest.row(2), [99, 0, 1, 2, 3, 99]);
        assert_eq!(dest.row(4), [99, 8, 9, 10, 11, 99]);
    }

    #[test]
    fn rotates_by_a_right_angle() {
        let (dest, _) = draw(
            Matrix {
                a: 0.0,
                b: 1.0,
                c: -1.0,
                d: 0.0,
                tx: 2.0,
                ty: 0.0,
            },
            (3, 4),
            None,
        );
        assert_eq!(dest.row(0), [8, 4, 0]);
        assert_eq!(dest.row(3), [11, 7, 3]);
    }

    #[test]
    fn clears_the_rest() {
        let (dest, _) = draw(
            Matrix {
                tx: 1.0,
                ty: 1.0,
                ..Matrix::IDENTITY
            },
            (6, 5),
            Some(7),
        );
        assert_eq!(dest.row(0), [7; 6]);
        assert_eq!(dest.row(1), [7, 0, 1, 2, 3, 7]);
        assert_eq!(dest.row(4), [7; 6]);
    }

    #[test]
    fn doubles_the_size() {
        let (dest, _) = draw(
            Matrix {
                a: 2.0,
                d: 2.0,
                tx: 0.5,
                ty: 0.5,
                ..Matrix::IDENTITY
            },
            (8, 6),
            None,
        );
        assert_eq!(dest.row(0), [0, 0, 1, 1, 2, 2, 3, 3]);
        assert_eq!(dest.row(5), [8, 8, 9, 9, 10, 10, 11, 11]);
    }
}
