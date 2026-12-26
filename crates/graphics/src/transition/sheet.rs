//! 平行四辺形に変形した画像。頂点を整数で受け取り、1 行ごとに画像の読み方を決める。

use super::scene::clamped;
use crate::Bitmap;

type Point = (i32, i32);

/// 変形した画像の、画面の 1 行分。`source` と `step` は 16 ビットの小数部を持つ。
struct Span {
    left: i32,
    right: i32,
    source: Point,
    step: Point,
}

pub struct Sheet<'a> {
    image: &'a Bitmap,
    top: i32,
    spans: Vec<Span>,
}

impl<'a> Sheet<'a> {
    /// 左上、右上、左下の画素を置く位置を指定する。
    pub fn new(image: &'a Bitmap, [origin, right, bottom]: [Point; 3]) -> Self {
        let opposite = (right.0 - origin.0 + bottom.0, right.1 - origin.1 + bottom.1);
        let corners = [origin, right, opposite, bottom];
        let highest = (0..4).min_by_key(|&index| corners[index].1).unwrap_or(0);
        // 同じ高さなら、先の頂点を選ぶ。
        let lowest = (0..4).rev().max_by_key(|&index| corners[index].1).unwrap_or(0);
        let size = (image.width(), image.height());
        let top = corners[highest].1.max(0);
        let end = corners[lowest].1.min(size.1 - 1);
        let outline = Outline {
            corners,
            size,
            lowest,
        };
        let mut left = Edge::new(&outline, 3, highest, top);
        let mut right = Edge::new(&outline, 1, highest, top);
        let spans = (top..=end)
            .map(|y| {
                let (mut from, mut to) = ((left.x >> 16, left.source), (right.x >> 16, right.source));
                if to.0 < from.0 {
                    std::mem::swap(&mut from, &mut to);
                }
                let length = to.0 - from.0 + 1;
                let step = |from: i32, to: i32| if length == 1 { 0 } else { (to - from + 1) / length };
                left.advance(&outline, y);
                right.advance(&outline, y);
                Span {
                    left: from.0,
                    right: to.0 + 1,
                    source: from.1,
                    step: (step(from.1.0, to.1.0), step(from.1.1, to.1.1)),
                }
            })
            .collect();
        Self { image, top, spans }
    }

    pub fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        let span = self.spans.get(usize::try_from(y - self.top).ok()?)?;
        (span.left..span.right).contains(&x).then(|| {
            let read = |source: i32, step: i32| source.wrapping_add((x - span.left).wrapping_mul(step)) >> 16;
            clamped(
                self.image,
                read(span.source.0, span.step.0),
                read(span.source.1, span.step.1),
            )
        })
    }
}

struct Outline {
    /// 左上から時計回り。
    corners: [Point; 4],
    size: Point,
    lowest: usize,
}

/// 上の頂点から下の頂点までの、左右どちらかの辺。
struct Edge {
    /// 次の頂点までの番号の差。4 で割った余りで数える。
    turn: usize,
    from: usize,
    x: i32,
    x_step: i32,
    source: Point,
    source_step: Point,
}

impl Edge {
    fn new(outline: &Outline, turn: usize, from: usize, top: i32) -> Self {
        let mut edge = Self {
            turn,
            from,
            x: 0,
            x_step: 0,
            source: (0, 0),
            source_step: (0, 0),
        };
        while edge.next() != outline.lowest && outline.corners[edge.next()].1 <= top {
            edge.from = edge.next();
        }
        edge.start(outline);
        let skipped = (top - outline.corners[edge.from].1).max(0);
        edge.step(skipped);
        edge
    }

    fn next(&self) -> usize {
        (self.from + self.turn) % 4
    }

    /// `from` の頂点から描き始める。
    fn start(&mut self, outline: &Outline) {
        let (from, to) = (self.from, self.next());
        let height = outline.corners[to].1 - outline.corners[from].1 + 1;
        let slope = |length: i32| {
            if height == 0 {
                65536
            } else {
                length.wrapping_mul(65536) / height
            }
        };
        let (width, tall) = outline.size;
        // 頂点に当たる、画像の中の位置。
        let place = |corner: usize| {
            (
                if matches!(corner, 1 | 2) { width } else { 0 },
                if corner >= 2 { tall } else { 0 },
            )
        };
        let (start, end) = (place(from), place(to));
        self.x = outline.corners[from].0.wrapping_mul(65536);
        self.x_step = slope(outline.corners[to].0 - outline.corners[from].0);
        self.source = ((start.0 * 65536 - 1).max(0), (start.1 * 65536 - 1).max(0));
        self.source_step = (slope(end.0 - start.0), slope(end.1 - start.1));
        if start.0 == end.0 {
            self.source_step.0 = 0;
        } else {
            self.source_step.1 = 0;
        }
    }

    fn step(&mut self, rows: i32) {
        let moved = |position: i32, step: i32| position.wrapping_add(step.wrapping_mul(rows));
        self.x = moved(self.x, self.x_step);
        self.source = (
            moved(self.source.0, self.source_step.0),
            moved(self.source.1, self.source_step.1),
        );
    }

    /// `y` の行を描き終えて、次の行へ進む。
    fn advance(&mut self, outline: &Outline, y: i32) {
        if outline.corners[self.next()].1 == y {
            self.from = self.next();
            while self.next() != outline.lowest && outline.corners[self.next()].1 == y {
                self.from = self.next();
            }
            self.start(outline);
        }
        self.step(1);
    }
}
