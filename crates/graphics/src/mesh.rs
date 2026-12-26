//! 変形した格子に画像を貼り付ける。

use std::cell::RefCell;

use rayon::prelude::*;

use crate::{Bitmap, Blend, Rect, blend::blend_row};

pub(crate) mod sampling;

use sampling::{Scratch, Tint};

/// 並列に描く単位の行数。
const BAND_ROWS: usize = 16;

/// 描く範囲をまとめて確かめる三角形の数。
const GROUP_TRIANGLES: usize = 64;

#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub x: f32,
    pub y: f32,
    /// 元の画像での位置 (画素)。
    pub u: f32,
    pub v: f32,
    /// 赤、緑、青、不透明度に掛ける値。
    pub tint: [f32; 4],
}

impl Vertex {
    fn values(&self) -> [f32; 6] {
        let [red, green, blue, alpha] = self.tint;
        [self.u, self.v, red, green, blue, alpha]
    }
}

/// 1 枚の画像を貼る格子。頂点は、上の行から順に並べる。
pub struct Mesh {
    pub texture: Bitmap,
    pub vertices: Vec<Vertex>,
    /// 横に並ぶ頂点の数。
    pub columns: usize,
    pub blend: Blend,
    pub masks: Vec<MaskUse>,
    pub wipe: Option<Wipe>,
}

/// 画像の不透明度の濃淡に沿って、少しずつ現れるようにする。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wipe {
    pub scale: f32,
    pub bias: f32,
}

impl Wipe {
    fn apply(self, colors: &mut [u32]) {
        let bias = self.bias * 255.0 + 0.5;
        for color in colors {
            // `as` は、0 から 255 までに収める。
            let alpha = ((*color >> 24) as f32 * self.scale + bias) as u8;
            *color = *color & 0xff_ffff | u32::from(alpha) << 24;
        }
    }
}

/// `draw_meshes` に渡したマスクの使い方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaskUse {
    pub index: usize,
    /// マスクの内側だけを描くか、外側だけを描くか。
    pub is_inside: bool,
}

impl MaskUse {
    fn apply(self, colors: &mut [u32], mask: &[u32]) {
        for (color, mask) in colors.iter_mut().zip(mask) {
            let ratio = if self.is_inside {
                mask >> 24
            } else {
                255 - (mask >> 24)
            };
            if ratio != 255 {
                *color = *color & 0xff_ffff | (((*color >> 24) * ratio + 127) / 255) << 24;
            }
        }
    }
}

impl Mesh {
    fn tint(&self) -> Tint {
        let first = self.vertices.first().map_or([1.0; 4], |vertex| vertex.tint);
        if self.vertices.iter().any(|vertex| vertex.tint != first) {
            Tint::Varying
        } else if first == [1.0; 4] {
            Tint::None
        } else {
            Tint::Uniform(first)
        }
    }

    /// 上の行から、それぞれ左から順に並べる。
    fn triangles(&self) -> impl Iterator<Item = [&Vertex; 3]> {
        let rows = self.vertices.len() / self.columns;
        (1..rows).flat_map(move |row| {
            (1..self.columns).flat_map(move |column| {
                let at = |row: usize, column: usize| &self.vertices[row * self.columns + column];
                let corners = [
                    at(row - 1, column - 1),
                    at(row - 1, column),
                    at(row, column),
                    at(row, column - 1),
                ];
                [
                    [corners[0], corners[2], corners[3]],
                    [corners[0], corners[1], corners[2]],
                ]
            })
        })
    }
}

/// 描く範囲に入る三角形だけに分けた格子。
struct Piece<'a> {
    mesh: &'a Mesh,
    tint: Tint,
    area: Rect,
    triangles: Vec<Triangle>,
    /// `GROUP_TRIANGLES` 個ごとの範囲。
    group_areas: Vec<Rect>,
}

impl Piece<'_> {
    fn triangles_in(&self, band: Band) -> impl Iterator<Item = &Triangle> {
        let groups = self.triangles.chunks(GROUP_TRIANGLES).zip(&self.group_areas);
        let groups = groups
            .filter(move |(_, area)| band.touches(**area))
            .flat_map(|(group, _)| group);
        groups.filter(move |triangle| band.touches(triangle.area))
    }
}

impl<'a> Piece<'a> {
    fn new(mesh: &'a Mesh, clip: Rect) -> Option<Self> {
        let triangles: Vec<_> = mesh
            .triangles()
            .filter_map(|vertices| Triangle::new(vertices, clip))
            .collect();
        let union = |areas: &mut dyn Iterator<Item = Rect>| areas.reduce(|all, area| all.union(&area));
        let group_areas: Vec<_> = triangles
            .chunks(GROUP_TRIANGLES)
            .filter_map(|group| union(&mut group.iter().map(|triangle| triangle.area)))
            .collect();
        let area = union(&mut group_areas.iter().copied())?;
        Some(Self {
            mesh,
            tint: mesh.tint(),
            area,
            triangles,
            group_areas,
        })
    }
}

fn pieces(meshes: &[Mesh], clip: Rect) -> Vec<Piece<'_>> {
    meshes
        .par_iter()
        .filter(|mesh| mesh.blend.opacity > 0)
        .filter_map(|mesh| Piece::new(mesh, clip))
        .collect()
}

/// 並列に描く、横に長い区画。
#[derive(Clone, Copy)]
struct Band {
    top: i32,
    bottom: i32,
    width: usize,
    clip: Rect,
}

impl Band {
    fn touches(&self, area: Rect) -> bool {
        area.top < self.bottom && area.bottom > self.top
    }

    fn size(&self) -> usize {
        (self.bottom - self.top) as usize * self.width
    }

    /// 部品をすべて重ねた、不透明度の形。
    fn mask(&self, pieces: &[Piece], scratch: &mut Scratch) -> Vec<u32> {
        let mut lines = vec![0; self.size()];
        pieces
            .iter()
            .for_each(|piece| self.draw(piece, &[], &mut lines, scratch));
        lines
    }

    fn draw(&self, piece: &Piece, masks: &[Option<Vec<u32>>], lines: &mut [u32], scratch: &mut Scratch) {
        scratch.prepare(self.size());
        let mut runs = [Run::default(); BAND_ROWS];
        let mut finish = |row: usize, run: Run, scratch: &mut Scratch| {
            if run.is_empty() {
                return;
            }
            let range = row * self.width + run.start..row * self.width + run.end;
            let colors = scratch.colors(&piece.mesh.texture, piece.tint, range.clone());
            if let Some(wipe) = piece.mesh.wipe {
                wipe.apply(colors);
            }
            for usage in &piece.mesh.masks {
                if let Some(mask) = &masks[usage.index] {
                    usage.apply(colors, &mask[range.clone()]);
                }
            }
            blend_row(&mut lines[range], colors, piece.mesh.blend);
        };
        for triangle in piece.triangles_in(*self) {
            for y in triangle.area.top.max(self.top)..triangle.area.bottom.min(self.bottom) {
                let Some(span) = triangle.span(y, self.clip) else {
                    continue;
                };
                let row = (y - self.top) as usize;
                if let Some(joined) = runs[row].join(span) {
                    runs[row] = joined;
                } else {
                    finish(row, std::mem::replace(&mut runs[row], span), scratch);
                }
                scratch.place(triangle, piece.tint, y, row * self.width, span);
            }
        }
        for (row, run) in runs.into_iter().enumerate() {
            finish(row, run, scratch);
        }
    }
}

/// 1 つの行の中で、続けて塗る画素の範囲。
#[derive(Clone, Copy, Default)]
struct Run {
    start: usize,
    end: usize,
}

impl Run {
    fn is_empty(self) -> bool {
        self.start >= self.end
    }

    /// 隙間も重なりもなく隣り合うなら、1 つにする。
    fn join(self, next: Self) -> Option<Self> {
        if self.is_empty() || self.end == next.start {
            Some(Self {
                start: if self.is_empty() { next.start } else { self.start },
                end: next.end,
            })
        } else {
            (next.end == self.start).then_some(Self {
                start: next.start,
                end: self.end,
            })
        }
    }
}

struct Triangle {
    area: Rect,
    /// 上から順に並べた頂点。
    corners: [(f32, f32); 3],
    origin: [f32; 6],
    horizontal: [f32; 6],
    vertical: [f32; 6],
}

/// `y` の高さで、辺が通る横位置。同じ辺なら、どちらの三角形から求めても同じ値になる。
fn crossing((x0, y0): (f32, f32), (x1, y1): (f32, f32), y: f32) -> f32 {
    x0 + (y - y0) * (x1 - x0) / (y1 - y0)
}

impl Triangle {
    fn new([a, b, c]: [&Vertex; 3], clip: Rect) -> Option<Self> {
        let range = |[a, b, c]: [f32; 3]| (a.min(b).min(c).floor() as i32, a.max(b).max(c).ceil() as i32);
        let ((left, right), (top, bottom)) = (range([a.x, b.x, c.x]), range([a.y, b.y, c.y]));
        let covered = Rect {
            left,
            top,
            right,
            bottom,
        }
        .intersect(&clip);
        if covered.is_empty() {
            return None;
        }
        let (ab, ac) = ((b.x - a.x, b.y - a.y), (c.x - a.x, c.y - a.y));
        let area = ab.0 * ac.1 - ab.1 * ac.0;
        if !area.is_finite() || area.abs() < 1e-6 {
            return None;
        }
        let (start, second, third) = (a.values(), b.values(), c.values());
        let gradient = |index: usize| {
            let (along, down) = (second[index] - start[index], third[index] - start[index]);
            (
                (along * ac.1 - down * ab.1) / area,
                (down * ab.0 - along * ac.0) / area,
            )
        };
        let horizontal = std::array::from_fn(|index| gradient(index).0);
        let vertical = std::array::from_fn(|index| gradient(index).1);
        let origin =
            std::array::from_fn(|index| start[index] - a.x * horizontal[index] - a.y * vertical[index]);
        let mut corners = [a, b, c].map(|vertex| (vertex.x, vertex.y));
        corners.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
        Some(Self {
            area: covered,
            corners,
            origin,
            horizontal,
            vertical,
        })
    }

    /// `y` の行で、中心がこの三角形に入る画素の範囲。
    fn span(&self, y: i32, clip: Rect) -> Option<Run> {
        let [top, middle, bottom] = self.corners;
        let y = y as f32 + 0.5;
        if y < top.1 || y >= bottom.1 {
            return None;
        }
        let long = crossing(top, bottom, y);
        let short = if y < middle.1 {
            crossing(top, middle, y)
        } else {
            crossing(middle, bottom, y)
        };
        let start = (long.min(short) - 0.5).ceil().max(clip.left as f32) as usize;
        let end = (long.max(short) - 0.5).ceil().min(clip.right as f32) as usize;
        (start < end).then_some(Run { start, end })
    }
}

impl Bitmap {
    /// 奥から順に描き、変わった範囲を返す。`masks` のそれぞれは、重ねた形を 1 つのマスクにする格子。
    pub fn draw_meshes(&mut self, clip: Rect, meshes: &[Mesh], masks: &[Vec<Mesh>]) -> Rect {
        let clip = clip.intersect(&self.bounds());
        if clip.is_empty() {
            return clip;
        }
        let masks: Vec<_> = masks.iter().map(|meshes| self::pieces(meshes, clip)).collect();
        let pieces = pieces(meshes, clip);
        let Some(changed) = pieces
            .iter()
            .map(|piece| piece.area)
            .reduce(|all, area| all.union(&area))
        else {
            return Rect::new(0, 0, 0, 0);
        };
        let width = self.width() as usize;
        let pixels = self.pixels_mut();
        let lines = &mut pixels[changed.top as usize * width..changed.bottom as usize * width];
        let draw = |index: usize, lines: &mut [u32], scratch: &mut Scratch| {
            let top = changed.top + (index * BAND_ROWS) as i32;
            let band = Band {
                top,
                bottom: top + (lines.len() / width) as i32,
                width,
                clip,
            };
            let mut drawn_masks = vec![None; masks.len()];
            for piece in pieces.iter().filter(|piece| band.touches(piece.area)) {
                for usage in &piece.mesh.masks {
                    drawn_masks[usage.index].get_or_insert_with(|| band.mask(&masks[usage.index], scratch));
                }
                band.draw(piece, &drawn_masks, lines, scratch);
            }
        };
        thread_local!(static SCRATCH: RefCell<Scratch> = RefCell::default());
        lines
            .par_chunks_mut(width * BAND_ROWS)
            .enumerate()
            .for_each(|(index, lines)| SCRATCH.with_borrow_mut(|scratch| draw(index, lines, scratch)));
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Method;

    fn vertex(x: f32, y: f32, u: f32, v: f32) -> Vertex {
        Vertex {
            x,
            y,
            u,
            v,
            tint: [1.0; 4],
        }
    }

    #[test]
    fn covers_every_pixel_once() {
        let mut target = Bitmap::new(40, 40, 0);
        let texture = Bitmap::new(8, 8, 0xff10_1010);
        // 傾いた格子でも、三角形の境目に隙間や重なりがない。
        let mut vertices = Vec::new();
        for row in 0..4 {
            for column in 0..4 {
                let (row, column) = (row as f32, column as f32);
                vertices.push(vertex(
                    5.3 + column * 7.7 + row * 1.3,
                    4.1 + row * 8.9 - column * 0.7,
                    4.0,
                    4.0,
                ));
            }
        }
        let blend = Blend::new(Method::PsAdditive, 255, false);
        target.draw_meshes(
            target.bounds(),
            &[Mesh {
                texture,
                vertices,
                columns: 4,
                blend,
                masks: vec![],
                wipe: None,
            }],
            &[],
        );
        let colors: std::collections::HashSet<u32> =
            target.pixels().iter().map(|color| color & 0xff).collect();
        assert_eq!(colors.len(), 2);
        for y in 0..40 {
            let row: Vec<_> = target.row(y).iter().map(|color| color & 0xff != 0).collect();
            assert!(row.windows(2).filter(|pair| pair[0] != pair[1]).count() <= 2);
        }
    }

    #[test]
    fn copies_unscaled_picture() {
        let pixels: Vec<u32> = (0..64).map(|index| 0xff00_0000 | (index * 0x030201)).collect();
        let texture = Bitmap::from_pixels(8, 8, pixels);
        let vertices = vec![
            vertex(2.0, 3.0, 0.0, 0.0),
            vertex(10.0, 3.0, 8.0, 0.0),
            vertex(2.0, 11.0, 0.0, 8.0),
            vertex(10.0, 11.0, 8.0, 8.0),
        ];
        let mut target = Bitmap::new(16, 16, 0);
        let blend = Blend::new(Method::Copy, 255, false);
        let mesh = Mesh {
            texture: texture.clone(),
            vertices,
            columns: 2,
            blend,
            masks: vec![],
            wipe: None,
        };
        let changed = target.draw_meshes(target.bounds(), &[mesh], &[]);
        assert_eq!(changed, Rect::new(2, 3, 8, 8));
        assert_eq!(target.crop(changed).pixels(), texture.pixels());
    }

    /// `(left, top)` から `(right, bottom)` までを塗る格子。
    fn square(left: f32, top: f32, right: f32, bottom: f32, color: u32, masks: Vec<MaskUse>) -> Mesh {
        let vertices = [(left, top), (right, top), (left, bottom), (right, bottom)]
            .map(|(x, y)| vertex(x, y, 0.5, 0.5))
            .to_vec();
        Mesh {
            texture: Bitmap::new(1, 1, color),
            vertices,
            columns: 2,
            blend: Blend::new(Method::AlphaOnAlpha, 255, false),
            masks,
            wipe: None,
        }
    }

    #[test]
    fn draws_only_inside_or_outside_of_masks() {
        let masks = [
            vec![
                square(2.0, 0.0, 6.0, 40.0, u32::MAX, vec![]),
                square(5.0, 0.0, 9.0, 40.0, u32::MAX, vec![]),
            ],
            vec![square(0.0, 20.0, 12.0, 40.0, u32::MAX, vec![])],
            vec![],
        ];
        let covered = |uses: &[(usize, bool)]| {
            let uses = uses
                .iter()
                .map(|(index, is_inside)| MaskUse {
                    index: *index,
                    is_inside: *is_inside,
                })
                .collect();
            let mut target = Bitmap::new(12, 40, 0);
            target.draw_meshes(
                target.bounds(),
                &[square(0.0, 0.0, 12.0, 40.0, 0xff11_2233, uses)],
                &masks,
            );
            target
                .pixels()
                .iter()
                .filter(|pixel| **pixel >> 24 == 255)
                .count()
        };
        assert_eq!(covered(&[(0, true)]), 7 * 40);
        assert_eq!(covered(&[(0, false)]), 5 * 40);
        assert_eq!(covered(&[(0, true), (1, false)]), 7 * 20);
        assert_eq!(covered(&[(2, true)]), 0);
    }

    #[test]
    fn wipes_along_opacity() {
        let levels = |scale: f32, bias: f32| {
            let mut colors = [0, 64, 128, 255].map(|alpha| alpha << 24 | 0x12_3456);
            Wipe { scale, bias }.apply(&mut colors);
            assert!(colors.iter().all(|color| color & 0xff_ffff == 0x12_3456));
            colors.map(|color| color >> 24)
        };
        assert_eq!(levels(1.0, 0.0), [0, 64, 128, 255]);
        assert_eq!(levels(2.0, -0.5), [0, 1, 129, 255]);
        assert_eq!(levels(1024.0, 1.0 - 1025.0 * 0.4), [0, 0, 255, 255]);
    }
}
