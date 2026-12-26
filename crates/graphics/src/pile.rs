//! 何枚もの画像を、まとめて重ねる。

use rayon::prelude::*;

use crate::{
    Bitmap, Blend, Method, Rect,
    affine::{SCRATCH, Scratch, Transformed},
    blend::blend_row,
    image::{JOB_PIXELS, PARALLEL_PIXELS},
};

enum Content {
    Image(Bitmap),
    Color(u32),
    Transformed(Transformed),
}

struct Sheet {
    area: Rect,
    /// 重ねる先の座標から、画像の座標への差。
    shift: (i32, i32),
    content: Content,
    blend: Blend,
}

impl Sheet {
    /// 下にあるものを完全に隠す。
    fn is_opaque(&self) -> bool {
        self.blend.is_plain_copy()
    }

    /// `y` の行の、`line` の部分を重ねる。
    fn draw_line(&self, y: i32, line: &mut [u32]) {
        let columns = self.area.left as usize..self.area.right as usize;
        let line = &mut line[columns.clone()];
        match &self.content {
            Content::Color(color) => line.fill(*color),
            Content::Image(image) => {
                let left = (self.area.left + self.shift.0) as usize;
                let row = &image.row(y + self.shift.1)[left..left + columns.len()];
                blend_row(line, row, self.blend);
            }
            Content::Transformed(picture) => SCRATCH.with_borrow_mut(|Scratch { colors, rows }| {
                let (y, left) = (y + self.shift.1, self.area.left + self.shift.0);
                if self.blend.is_plain_copy() {
                    return picture.draw_line(y, left, line, rows);
                }
                if colors.len() < line.len() {
                    colors.resize(line.len(), 0);
                }
                let colors = &mut colors[..line.len()];
                picture.draw_line(y, left, colors, rows);
                blend_row(line, colors, self.blend);
            }),
        }
    }
}

/// `target` に重ねるものを、奥から順にためておく。捨てるときに、すべて重ねる。
///
/// 1 枚ずつ全体に重ねるより、狭い範囲ごとにすべてを重ねるほうが、メモリーとのやり取りが少ない。
pub struct Pile<'a> {
    target: &'a mut Bitmap,
    sheets: Vec<Sheet>,
}

impl<'a> Pile<'a> {
    pub fn new(target: &'a mut Bitmap) -> Self {
        Self {
            target,
            sheets: Vec::new(),
        }
    }

    /// `source` の `source_area` を、左上が `(x, y)` に来るように重ねる。
    pub fn draw(&mut self, x: i32, y: i32, source: &Bitmap, source_area: Rect, blend: Blend) {
        let content = Content::Image(source.clone());
        self.draw_content((x, y), content, source.bounds(), source_area, blend);
    }

    /// 変形した画像の `source_area` を、左上が `(x, y)` に来るように重ねる。
    pub fn draw_transformed(&mut self, x: i32, y: i32, source: Transformed, source_area: Rect, blend: Blend) {
        let bounds = source.bounds();
        self.draw_content((x, y), Content::Transformed(source), bounds, source_area, blend);
    }

    fn draw_content(
        &mut self,
        (x, y): (i32, i32),
        content: Content,
        bounds: Rect,
        source_area: Rect,
        blend: Blend,
    ) {
        let (area, shift_x, shift_y) = self.target.clip(x, y, &bounds, source_area);
        if blend.opacity != 0 || blend.method == Method::Copy {
            self.add(Sheet {
                area,
                shift: (shift_x, shift_y),
                content,
                blend,
            });
        }
    }

    pub fn fill(&mut self, area: Rect, color: u32) {
        self.add(Sheet {
            area: area.intersect(&self.target.bounds()),
            shift: (0, 0),
            content: Content::Color(color),
            blend: Blend::COPY,
        });
    }

    fn add(&mut self, sheet: Sheet) {
        if sheet.area.is_empty() {
            return;
        }
        if sheet.is_opaque() {
            self.sheets
                .retain(|hidden| !sheet.area.contains_rect(&hidden.area));
        }
        self.sheets.push(sheet);
    }

    /// ここまでを重ね終えた `target`。
    pub fn target(&mut self) -> &mut Bitmap {
        self.flush();
        self.target
    }

    fn flush(&mut self) {
        let sheets = std::mem::take(&mut self.sheets);
        let Some(area) = sheets
            .iter()
            .map(|sheet| sheet.area)
            .reduce(|all, area| all.union(&area))
        else {
            return;
        };
        let width = self.target.width() as usize;
        let draw = |top: i32, lines: &mut [u32]| {
            let bottom = top + (lines.len() / width) as i32;
            for sheet in &sheets {
                for y in sheet.area.top.max(top)..sheet.area.bottom.min(bottom) {
                    let start = (y - top) as usize * width;
                    sheet.draw_line(y, &mut lines[start..start + width]);
                }
            }
        };
        let lines = &mut self.target.pixels_mut()[area.top as usize * width..area.bottom as usize * width];
        let pixels: usize = sheets
            .iter()
            .map(|sheet| (sheet.area.width() * sheet.area.height()) as usize)
            .sum();
        if pixels < PARALLEL_PIXELS {
            return draw(area.top, lines);
        }
        let rows = (JOB_PIXELS * 2).div_ceil(width);
        lines
            .par_chunks_mut(width * rows)
            .enumerate()
            .for_each(|(job, lines)| draw(area.top + (job * rows) as i32, lines));
    }
}

impl Drop for Pile<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piles_like_one_by_one() {
        let sheet = |seed: u32| {
            let pixels = (0..200 * 150_u32).map(|index| (index ^ seed).wrapping_mul(0x9e37_79b1));
            Bitmap::from_pixels(200, 150, pixels.collect())
        };
        let steps = [
            (-20, 10, 1, Blend::new(Method::Alpha, 255, false)),
            (30, -5, 2, Blend::new(Method::PsAdditive, 200, true)),
            (0, 40, 3, Blend::COPY),
            (15, 60, 4, Blend::new(Method::Copy, 255, true)),
            (90, 90, 5, Blend::new(Method::Alpha, 0, false)),
            (5, 45, 6, Blend::new(Method::PsScreen, 255, false)),
        ];
        let mut expected = sheet(9);
        let mut result = expected.clone();
        let mut pile = Pile::new(&mut result);
        for (index, (x, y, seed, blend)) in steps.into_iter().enumerate() {
            let source = sheet(seed);
            let area = Rect::new(3, 2, 170, 120);
            expected.draw(x, y, &source, area, blend);
            pile.draw(x, y, &source, area, blend);
            if index == 1 {
                pile.target().set(50, 50, 7);
                expected.set(50, 50, 7);
            }
            if index == 3 {
                expected.fill(Rect::new(60, 60, 30, 500), 5);
                pile.fill(Rect::new(60, 60, 30, 500), 5);
            }
        }
        drop(pile);
        assert!(result.pixels() == expected.pixels());
    }
}
