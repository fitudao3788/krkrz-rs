//! いくつもの波紋。

use super::spans::{Cover, Span};
use super::{Images, Moment, Scene, Shader, clamped};
use crate::blend::mix;

/// 波紋がすべて通り過ぎたときの、混ぜる割合。画像の役が 2 度入れ替わったあとの値になる。
const FULL_LEVEL: i32 = 765;

/// 原作の DLL が使う 2π。わずかに小さい。
const TAU: f64 = 6.283_185_271_795_864_5;

/// 波紋の並びと形を決める値。
pub struct RippleShape {
    /// 波紋の数。最後の波紋は、画像の中央から広がる。
    pub count: usize,
    pub wave_count: i32,
    /// 波の長さ。
    pub width: i32,
    pub drift: i32,
    /// 縦に対する、横の広がりの比。
    pub roundness: f64,
    /// 最後の波紋の遅れ。
    pub last_delay: f64,
}

struct Ring {
    center: (i32, i32),
    start: i64,
    /// 画像の隅を通り過ぎるまでの時間。
    duration: i64,
}

/// 波の中の位置ごとの、縦のずれと、混ぜる割合。
type WaveTable = Vec<(i32, i32)>;

pub struct MultiRipple {
    rings: Vec<Ring>,
    /// 1 ミリ秒に進む距離の 1024 倍。
    speed: i64,
    waves: WaveTable,
    /// 通り過ぎた波紋 1 つが進める、混ぜる割合。
    share: i32,
    distances: Distances,
    roundness: f64,
}

/// 縦横に離れた画素の数ごとの、中心からの距離。
struct Distances {
    values: Vec<u16>,
    size: (i32, i32),
}

impl Distances {
    fn new(roundness: f64, size: (i32, i32)) -> Self {
        let row = |down: i32| {
            (0..size.0).map(move |across| {
                let across = f64::from(across * across) / roundness / roundness;
                (across + f64::from(down * down)).sqrt() as u16
            })
        };
        Self {
            values: (0..size.1).flat_map(row).collect(),
            size,
        }
    }

    fn between(&self, center: (i32, i32), x: i32, y: i32) -> i32 {
        let (across, down) = ((x - center.0).abs(), (y - center.1).abs());
        i32::from(self.values[(down * self.size.0 + across) as usize])
    }

    /// 最も遠い隅までの距離。
    fn farthest(&self, center: (i32, i32)) -> i32 {
        let (right, bottom) = (self.size.0 - 1, self.size.1 - 1);
        [(0, 0), (right, 0), (0, bottom), (right, bottom)]
            .map(|(x, y)| self.between(center, x, y))
            .into_iter()
            .fold(0, i32::max)
    }
}

impl MultiRipple {
    /// `random` は 0 以上の乱数を返す。中央以外の波紋の位置を決める。
    pub fn new(shape: &RippleShape, size: (i32, i32), duration: u64, random: impl FnMut() -> i32) -> Self {
        let duration = duration.max(1) as i64;
        let distances = Distances::new(shape.roundness, size);
        let length = shape.width * shape.wave_count;
        let share = FULL_LEVEL / shape.count as i32;
        let reach = (f64::from(size.0) / shape.roundness).max(f64::from(size.1)) as i64;
        let time = if shape.count == 1 { duration } else { duration / 2 };
        let speed = ((reach + i64::from(length)) * 1024 / time.max(1)).max(1);
        let mut rings: Vec<Ring> = centers(shape.count, size, random)
            .into_iter()
            .map(|center| Ring {
                center,
                start: 0,
                duration: i64::from(distances.farthest(center) + length) * 1024 / speed,
            })
            .collect();
        set_starts(&mut rings, duration, shape.last_delay);
        Self {
            rings,
            speed,
            waves: waves(shape, share),
            share,
            distances,
            roundness: shape.roundness,
        }
    }

    /// `elapsed` までに広がり始めた波紋の数。
    pub fn started(&self, elapsed: u64) -> usize {
        self.rings
            .iter()
            .filter(|ring| ring.start < elapsed as i64)
            .count()
    }
}

fn waves(shape: &RippleShape, share: i32) -> WaveTable {
    let length = shape.width * shape.wave_count;
    (0..length)
        .map(|position| {
            let wave = (f64::from(position) * TAU / f64::from(shape.width)).sin();
            let moved = wave * f64::from(shape.drift) * f64::from(length - position) / f64::from(length);
            (moved as i32, position * share / length)
        })
        .collect()
}

fn centers(count: usize, (width, height): (i32, i32), mut random: impl FnMut() -> i32) -> Vec<(i32, i32)> {
    let mut centers = vec![(width / 2, height / 2)];
    while centers.len() < count {
        let near = centers[centers.len() - 1];
        // 次の波紋の近くは避ける。
        let center = loop {
            let center = (random() % width, random() % height);
            if (center.0 - near.0).abs() + (center.1 - near.1).abs() >= (width + height) / 20 {
                break center;
            }
        };
        centers.push(center);
    }
    centers.reverse();
    centers
}

/// すべての波紋が時間内に通り過ぎるように、始まりを等しい間隔で並べる。
fn set_starts(rings: &mut [Ring], duration: i64, last_delay: f64) {
    let last = rings.len() - 1;
    if last == 0 {
        return;
    }
    let last_order = last as f64 + (last_delay - 1.0);
    let last_interval = (duration - rings[last].duration) as f64 / last_order;
    let interval = (1..last)
        .map(|index| (duration - rings[index].duration) / index as i64)
        .fold(duration, i64::min)
        .min(last_interval as i64);
    for (index, ring) in rings[..last].iter_mut().enumerate() {
        ring.start = index as i64 * interval;
    }
    rings[last].start = (last_order * interval as f64) as i64;
}

/// 広がっている途中の波紋。
struct Running {
    center: (i32, i32),
    /// 進んだ距離。
    front: i32,
    /// 揺れの強さ。
    strength: i32,
    span: Span,
}

/// 画像の幅を `running` の区切りで分けて、列ごとに、属する区間の両端を返す。
fn sections(running: &[Running], width: i32) -> Vec<(i32, i32)> {
    let mut edges: Vec<i32> = running
        .iter()
        .flat_map(|ring| ring.span.edges())
        .filter(|edge| (1..width).contains(edge))
        .chain([0, width])
        .collect();
    edges.sort_unstable();
    edges.dedup();
    edges
        .windows(2)
        .flat_map(|pair| (pair[0]..pair[1]).map(|_| (pair[0], pair[1])))
        .collect()
}

impl MultiRipple {
    fn running(&self, elapsed: i64) -> Vec<Running> {
        let length = self.waves.len() as i32;
        self.rings
            .iter()
            .filter(|ring| elapsed > ring.start && elapsed < ring.start + ring.duration)
            .map(|ring| {
                let own = elapsed - ring.start;
                let front = ((own * self.speed) >> 10) as i32;
                Running {
                    center: ring.center,
                    front,
                    strength: 255 - (own * 256 / ring.duration) as i32,
                    span: Span::new(ring.center, front, length, self.roundness),
                }
            })
            .collect()
    }
}

impl Scene for MultiRipple {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let (width, height) = images.size();
        let elapsed = moment.elapsed as i64;
        let finished = self
            .rings
            .iter()
            .filter(|ring| elapsed >= ring.start + ring.duration)
            .count() as i32;
        let running = self.running(elapsed);
        let sections = sections(&running, width);
        Box::new(move |x, y| {
            let section = sections[x as usize];
            let (mut level, mut moved, mut touched) = (finished * self.share, 0, 0);
            let mut alone = 0;
            for ring in &running {
                match ring.span.cover(y, section) {
                    Cover::Outside => continue,
                    Cover::Passed => {
                        level += self.share;
                        continue;
                    }
                    Cover::Touched => touched += 1,
                }
                let behind = ring.front - self.distances.between(ring.center, x, y);
                if behind < 0 {
                    continue;
                }
                if let Some((height, passed)) = self.waves.get(behind as usize) {
                    level += passed;
                    moved += (height * ring.strength) >> 8;
                    alone = -((-height * ring.strength) >> 8);
                } else {
                    level += self.share;
                }
            }
            // 波紋が 1 つだけの区間では、反対の向きに丸める。
            let row = y - if touched == 1 { alone } else { moved };
            let row = row.clamp(0, height - 1);
            let (before, after) = (clamped(images.before, x, row), clamped(images.after, x, row));
            // 割合が 256 を越えるたびに、2 つの画像の役が入れ替わる。
            let ratio = level as u32 & 0xff;
            let color = if level & 0x100 == 0 {
                mix(before, after, ratio)
            } else {
                mix(after, before, ratio)
            };
            color | 0xff00_0000
        })
    }
}
