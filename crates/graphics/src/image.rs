//! 矩形と、書き換えるまで複製しない画像。

use std::sync::Arc;

use rayon::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn new(left: i32, top: i32, width: i32, height: i32) -> Self {
        Self {
            left,
            top,
            right: left.saturating_add(width),
            bottom: top.saturating_add(height),
        }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn is_empty(&self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    pub fn intersect(&self, other: &Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    /// 両方を囲む矩形。
    pub fn union(&self, other: &Self) -> Self {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn offset(&self, x: i32, y: i32) -> Self {
        Self {
            left: self.left + x,
            top: self.top + y,
            right: self.right + x,
            bottom: self.bottom + y,
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn contains_rect(&self, other: &Self) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }
}

/// これより多い画素を扱うときは複数のスレッドで処理する。
pub(crate) const PARALLEL_PIXELS: usize = 100 * 100;
/// 1 つのスレッドに一度に渡す画素の数。細かく分けすぎると、受け渡しの手間が増える。
pub(crate) const JOB_PIXELS: usize = 1 << 14;

/// 書き換えるときにだけ複製される画像。
#[derive(Clone)]
pub struct Image<T> {
    width: i32,
    height: i32,
    pixels: Arc<Vec<T>>,
}

pub type Bitmap = Image<u32>;
pub type Mask = Image<u8>;

impl<T: Copy + Send + Sync> Image<T> {
    pub fn new(width: i32, height: i32, fill: T) -> Self {
        let (width, height) = (width.max(0), height.max(0));
        Self::from_pixels(width, height, vec![fill; width as usize * height as usize])
    }

    pub fn from_pixels(width: i32, height: i32, pixels: Vec<T>) -> Self {
        assert_eq!(
            pixels.len(),
            width as usize * height as usize,
            "画素数が大きさと合わない"
        );
        Self {
            width,
            height,
            pixels: Arc::new(pixels),
        }
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    pub fn pixels(&self) -> &[T] {
        &self.pixels
    }

    pub fn shared_pixels(&self) -> Arc<Vec<T>> {
        self.pixels.clone()
    }

    pub fn pixels_mut(&mut self) -> &mut [T] {
        Arc::<Vec<T>>::make_mut(&mut self.pixels)
    }

    /// ほかでも使われていて、書き換えると複製される。
    pub fn is_shared(&self) -> bool {
        Arc::strong_count(&self.pixels) > 1
    }

    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.pixels, &other.pixels) && self.width == other.width
    }

    pub fn row(&self, y: i32) -> &[T] {
        let start = y as usize * self.width as usize;
        &self.pixels[start..start + self.width as usize]
    }

    pub fn get(&self, x: i32, y: i32) -> Option<T> {
        self.bounds()
            .contains(x, y)
            .then(|| self.pixels[(y * self.width + x) as usize])
    }

    pub fn set(&mut self, x: i32, y: i32, value: T) {
        if self.bounds().contains(x, y) {
            let index = (y * self.width + x) as usize;
            self.pixels_mut()[index] = value;
        }
    }

    /// 左上を残して大きさを変え、広がった部分を塗る。
    pub fn resize(&mut self, width: i32, height: i32, fill: T) {
        if (width, height) == (self.width, self.height) {
            return;
        }
        let mut resized = Self::new(width, height, fill);
        resized.copy(0, 0, self, self.bounds());
        *self = resized;
    }

    /// `area` の各行を、行番号とともに処理する。`area` は画像の内側に切り詰める。
    pub fn for_each_row(&mut self, area: Rect, operation: impl Fn(i32, &mut [T]) + Sync + Send) {
        let area = area.intersect(&self.bounds());
        if area.is_empty() {
            return;
        }
        let width = self.width as usize;
        let columns = area.left as usize..area.right as usize;
        let lines = &mut self.pixels_mut()[area.top as usize * width..area.bottom as usize * width];
        if columns.len() * area.height() as usize >= PARALLEL_PIXELS {
            let rows = JOB_PIXELS.div_ceil(columns.len());
            lines
                .par_chunks_mut(width * rows)
                .enumerate()
                .for_each(|(job, lines)| {
                    let top = area.top + (job * rows) as i32;
                    for (index, line) in lines.chunks_mut(width).enumerate() {
                        operation(top + index as i32, &mut line[columns.clone()]);
                    }
                });
        } else {
            for (index, line) in lines.chunks_mut(width).enumerate() {
                operation(area.top + index as i32, &mut line[columns.clone()]);
            }
        }
    }

    pub fn fill(&mut self, area: Rect, value: T) {
        if area.contains_rect(&self.bounds()) && self.is_shared() {
            *self = Self::new(self.width, self.height, value);
            return;
        }
        self.for_each_row(area, |_, line| line.fill(value));
    }

    /// 転送先と転送元の両方に収まる範囲を、転送先の座標で返す。2 つ目は転送元への差。
    pub fn clip(&self, x: i32, y: i32, source: &Rect, source_area: Rect) -> (Rect, i32, i32) {
        let (shift_x, shift_y) = (source_area.left - x, source_area.top - y);
        let area = source_area
            .intersect(source)
            .offset(-shift_x, -shift_y)
            .intersect(&self.bounds());
        (area, shift_x, shift_y)
    }

    /// 転送元の行と組にして処理する。
    pub fn combine<S: Copy + Send + Sync>(
        &mut self,
        x: i32,
        y: i32,
        source: &Image<S>,
        source_area: Rect,
        operation: impl Fn(&mut [T], &[S]) + Sync + Send,
    ) {
        let (area, shift_x, shift_y) = self.clip(x, y, &source.bounds(), source_area);
        if area.is_empty() {
            return;
        }
        let columns = (area.left + shift_x) as usize..(area.right + shift_x) as usize;
        self.for_each_row(area, |line_y, line| {
            operation(line, &source.row(line_y + shift_y)[columns.clone()])
        });
    }

    pub fn copy(&mut self, x: i32, y: i32, source: &Self, source_area: Rect) {
        let covers = (x, y) == (0, 0)
            && source_area.contains_rect(&source.bounds())
            && (source.width, source.height) == (self.width, self.height)
            && (source_area.left, source_area.top) == (0, 0);
        if covers {
            *self = source.clone();
            return;
        }
        self.combine(x, y, source, source_area, |line, from| line.copy_from_slice(from));
    }

    pub fn crop(&self, area: Rect) -> Self {
        let area = area.intersect(&self.bounds());
        if area == self.bounds() {
            return self.clone();
        }
        let mut pixels = Vec::with_capacity((area.width().max(0) * area.height().max(0)) as usize);
        for y in area.top..area.bottom {
            pixels.extend_from_slice(&self.row(y)[area.left as usize..area.right as usize]);
        }
        Self::from_pixels(area.width().max(0), area.height().max(0), pixels)
    }

    pub fn flip_horizontal(&mut self, area: Rect) {
        self.for_each_row(area, |_, line| line.reverse());
    }

    pub fn flip_vertical(&mut self, area: Rect) {
        let area = area.intersect(&self.bounds());
        if area.is_empty() {
            return;
        }
        let source = self.clone();
        self.for_each_row(area, |y, line| {
            let from = source.row(area.top + area.bottom - 1 - y);
            line.copy_from_slice(&from[area.left as usize..area.right as usize]);
        });
    }
}
