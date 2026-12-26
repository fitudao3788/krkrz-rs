//! 三角形を変形させながら切り替える。

use super::{Images, Moment, Scene, Shader, clamped};

type Triangle = [(f64, f64); 3];

pub struct Morphing {
    /// 変形の前と後の三角形。
    pub triangles: Vec<[Triangle; 2]>,
}

impl Scene for Morphing {
    fn shader<'a>(&'a self, images: Images<'a>, moment: Moment) -> Shader<'a> {
        let progress = moment.progress();
        let between = |from: (f64, f64), to: (f64, f64)| {
            (
                from.0 + (to.0 - from.0) * progress,
                from.1 + (to.1 - from.1) * progress,
            )
        };
        let current: Vec<Triangle> = self
            .triangles
            .iter()
            .map(|[before, after]| std::array::from_fn(|index| between(before[index], after[index])))
            .collect();
        let ratio = moment.ratio();
        Box::new(move |x, y| {
            for (now, [before, after]) in current.iter().zip(&self.triangles) {
                let Some(weights) = weights(now, (f64::from(x), f64::from(y))) else {
                    continue;
                };
                let [before, after] =
                    [(images.before, before), (images.after, after)].map(|(image, triangle)| {
                        let sum = |part: fn(&(f64, f64)) -> f64| {
                            triangle
                                .iter()
                                .zip(weights)
                                .map(|(point, weight)| part(point) * weight)
                                .sum::<f64>()
                        };
                        clamped(image, sum(|point| point.0) as i32, sum(|point| point.1) as i32)
                    });
                return images.mix(before, after, ratio);
            }
            images.mixed_at(x, y, ratio)
        })
    }
}

/// 三角形の中での、3 つの頂点の重み。外なら `None`。
fn weights([a, b, c]: &Triangle, (x, y): (f64, f64)) -> Option<[f64; 3]> {
    let area = (b.1 - c.1) * (a.0 - c.0) + (c.0 - b.0) * (a.1 - c.1);
    if area.abs() < 1e-6 {
        return None;
    }
    let first = ((b.1 - c.1) * (x - c.0) + (c.0 - b.0) * (y - c.1)) / area;
    let second = ((c.1 - a.1) * (x - c.0) + (a.0 - c.0) * (y - c.1)) / area;
    let weights = [first, second, 1.0 - first - second];
    weights.iter().all(|weight| *weight >= -1e-6).then_some(weights)
}
