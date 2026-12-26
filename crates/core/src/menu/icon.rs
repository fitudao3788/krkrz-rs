//! ウィンドウを操作する項目の絵。

use krkrz_graphics::{Bitmap, Rect};

/// 絵の幅と高さの半分。
const REACH: f32 = 5.0;
const THICKNESS: f32 = 1.2;

type Line = [(f32, f32); 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Icon {
    Minimize,
    Restore,
    Maximize,
    Close,
}

impl Icon {
    /// Windows の `HBMMENU_…` の番号。
    pub fn from_number(number: i64) -> Option<Self> {
        match number {
            2 | 9 => Some(Self::Restore),
            3 | 7 | 11 => Some(Self::Minimize),
            10 => Some(Self::Maximize),
            5 | 6 | 8 => Some(Self::Close),
            _ => None,
        }
    }

    /// 中央を原点とし、端を 1 とした線。
    fn lines(self) -> Vec<Line> {
        let square = |left: f32, top: f32, size: f32| {
            let (right, bottom) = (left + size, top + size);
            [
                [(left, top), (right, top)],
                [(right, top), (right, bottom)],
                [(right, bottom), (left, bottom)],
                [(left, bottom), (left, top)],
            ]
        };
        match self {
            Self::Minimize => vec![[(-1.0, 0.0), (1.0, 0.0)]],
            Self::Maximize => square(-1.0, -1.0, 2.0).into(),
            Self::Close => vec![[(-1.0, -1.0), (1.0, 1.0)], [(1.0, -1.0), (-1.0, 1.0)]],
            Self::Restore => {
                let mut lines = Vec::from(square(-1.0, -0.4, 1.4));
                // 後ろのウィンドウの、隠れていない部分。
                let behind = [(-0.4, -0.4), (-0.4, -1.0), (1.0, -1.0), (1.0, 0.4), (0.4, 0.4)];
                lines.extend(behind.windows(2).map(|ends| [ends[0], ends[1]]));
                lines
            }
        }
    }

    /// `row` の中央に描く。
    pub fn draw(self, target: &mut Bitmap, row: Rect, scale: f32, color: u32) {
        let (reach, thickness) = ((REACH * scale).round(), (THICKNESS * scale).round().max(1.0));
        let center = (
            ((row.left + row.right) / 2) as f32,
            ((row.top + row.bottom) / 2) as f32,
        );
        let clip = row.intersect(&target.bounds());
        let lines = self.lines();
        for y in clip.top..clip.bottom {
            for x in clip.left..clip.right {
                let at = ((x as f32 - center.0) / reach, (y as f32 - center.1) / reach);
                let distance = lines
                    .iter()
                    .map(|line| distance(at, *line) * reach)
                    .fold(f32::MAX, f32::min);
                let coverage = (thickness / 2.0 + 0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let below = target.get(x, y).unwrap_or(0);
                    target.set(x, y, mix(below, color, coverage));
                }
            }
        }
    }
}

fn distance((x, y): (f32, f32), [start, end]: Line) -> f32 {
    let (width, height) = (end.0 - start.0, end.1 - start.1);
    let along = ((x - start.0) * width + (y - start.1) * height) / (width * width + height * height);
    let along = along.clamp(0.0, 1.0);
    (x - start.0 - along * width).hypot(y - start.1 - along * height)
}

fn mix(below: u32, above: u32, ratio: f32) -> u32 {
    let channel = |shift: u32| {
        let [below, above] = [below, above].map(|color| (color >> shift & 0xff) as f32);
        ((below + (above - below) * ratio).round() as u32) << shift
    };
    0xff00_0000 | channel(16) | channel(8) | channel(0)
}
