//! 六角形ごとに裏返しながら切り替える。

use super::{Images, Moment, Scene, Shader, pixel};

/// 裏返る動きの段階の数。最後の段階では、切り替え後の画像がそのまま見える。
const STEP_COUNT: usize = 64;
/// 1 段階ごとに、六角形の幅が変わる割合 (百分率)。
const NARROWING: i32 = 3;
/// 前半と後半の始まりの幅 (百分率)。
const START_WIDTHS: [i32; 2] = [100, -96];
/// 奇数列の六角形が遅れる量。
const ODD_DELAY: i32 = 32;
/// 最初と最後の六角形の、始まる時間の差。
const TOTAL_DELAY: i32 = 160;

/// 画素の属する六角形が始まるまでの遅れと、`steps` での位置。
#[derive(Clone, Copy, Default)]
struct Cell {
    delay: u16,
    place: u16,
}

/// 六角形の中の 1 画素が写すもの。
#[derive(Clone, Copy, PartialEq, Debug)]
enum Face {
    Empty,
    Before(i32),
    After(i32),
}

pub struct HoneyTurn {
    width: i32,
    cells: Vec<Cell>,
    /// 段階ごとの、六角形を囲む長方形の中身。
    steps: Vec<Vec<Face>>,
}

impl HoneyTurn {
    /// `side` は六角形の一辺の長さ。
    pub fn new(side: i32, (width, height): (i32, i32)) -> Self {
        let side = side.max(2);
        let mut steps: Vec<_> = (0..STEP_COUNT as i32 - 1)
            .map(|step| {
                let is_after = step >= STEP_COUNT as i32 / 2;
                let percent = if is_after {
                    START_WIDTHS[1] + step * NARROWING
                } else {
                    START_WIDTHS[0] - step * NARROWING
                };
                faces(side, percent, is_after)
            })
            .collect();
        steps.push(vec![Face::After(0); steps[0].len()]);
        Self {
            width,
            cells: cells(side, width, height),
            steps,
        }
    }
}

/// 六角形の半分の高さ。
fn half_height(side: i32) -> i32 {
    (f64::from(side) * 3f64.sqrt() / 2.0) as i32
}

/// 六角形の斜めの辺が、`row` 行目で横に進む長さ。
fn slant(row: i32) -> i32 {
    (f64::from(row) * 2.0 / 3f64.sqrt() + 1.5) as i32
}

/// 幅を `percent` に縮めた六角形。
fn faces(side: i32, percent: i32, is_after: bool) -> Vec<Face> {
    let half = half_height(side);
    let mut faces = Vec::with_capacity((half * side * 4) as usize);
    for row in (0..half).chain((1..=half).rev()) {
        let full = slant(row) + side;
        let narrow = full * percent / 100;
        let margin = ((side * 2 - full) / 2).max(0);
        let gap = ((full - narrow) / 2).max(0);
        // 余白には隣の六角形が重なるため、ほとんど見えない。
        let full_end = faces.len() + (margin + full) as usize;
        let end = full_end.max(faces.len() + side as usize * 2);
        faces.resize(faces.len() + margin as usize, Face::After(0));
        faces.resize(faces.len() + gap as usize, Face::Empty);
        faces.extend((0..narrow).map(|index| {
            let from_center = index - narrow / 2;
            let offset = from_center * full / narrow - from_center;
            if is_after {
                Face::After(offset)
            } else {
                Face::Before(offset)
            }
        }));
        faces.resize(full_end.max(faces.len()), Face::Empty);
        faces.resize(end, Face::After(0));
    }
    faces
}

fn cells(side: i32, width: i32, height: i32) -> Vec<Cell> {
    let half = half_height(side);
    let columns = (width - side / 2) / side;
    let columns = (columns * 2 + i32::from(columns != 0) + 2) / 3;
    let count = ((height / half + 1) / 2 + 1) * columns;
    let mut cells = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        let (band, row) = (y / half, y % half);
        let edge = if band % 2 == 0 {
            side - slant(row)
        } else {
            slant(row)
        };
        // 左端だけは、辺の途中から始まる。
        let lengths = std::iter::once(edge / 2).chain([side - edge, edge].into_iter().cycle());
        let mut x = 0;
        for (index, length) in lengths.enumerate() {
            let column = index as i32 / 3;
            let (pair, is_odd) = (column / 2, column % 2 != 0);
            let lower = band + (band + column) % 2;
            let number = lower / 2 * columns + lower % 2 * ((columns + 1) / 2) + pair;
            let delay = number * TOTAL_DELAY / count + if is_odd { ODD_DELAY } else { 0 };
            let left = pair * side * 3 + if is_odd { side } else { -(side / 2) };
            let start = (y - (lower - 1) * half) * side * 2 - left;
            let end = x + length.min(width - x).max(0);
            cells.extend((x..end).map(|x| Cell {
                delay: delay as u16,
                place: (start + x) as u16,
            }));
            x = end;
            if x == width {
                break;
            }
        }
    }
    cells
}

impl Scene for HoneyTurn {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let progress = moment.scaled(255);
        Box::new(move |x, y| {
            let cell = self.cells[(y * self.width + x) as usize];
            let step = (progress - i32::from(cell.delay)).clamp(0, STEP_COUNT as i32 - 1);
            let face = self.steps[step as usize].get(usize::from(cell.place));
            let color = match face.copied().unwrap_or(Face::Empty) {
                Face::Empty => None,
                Face::Before(offset) => pixel(images.before, x + offset, y),
                Face::After(offset) => pixel(images.after, x + offset, y),
            };
            color.unwrap_or(0)
        })
    }
}
