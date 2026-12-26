//! 波紋がかかる範囲。原作の DLL は、波の有無を画素ごとではなく、
//! 円を長方形で近似した範囲と、横の区間との重なりで決める。

/// 長方形の角を置く向き (ラジアン)。
const CORNER_ANGLE: f64 = 0.603_185_786_092_403;

/// 中心からの、横と縦の半分の長さ。
type Extent = (i32, i32);

/// 区間から見た、波紋の状態。
pub enum Cover {
    /// まだ届いていない。
    Outside,
    /// 波がかかりうる。
    Touched,
    /// 通り過ぎた。
    Passed,
}

pub struct Span {
    center: (i32, i32),
    /// 円を外側から覆う長方形。
    outer: [Extent; 3],
    /// 波が通り過ぎた、円の内側に収まる長方形。
    inner: [Option<Extent>; 2],
}

impl Span {
    /// `front` は波の先頭が進んだ距離、`length` は波の長さ。
    pub fn new(center: (i32, i32), front: i32, length: i32, roundness: f64) -> Self {
        let roundness = f64::from(roundness as f32);
        let (sin, cos) = CORNER_ANGLE.sin_cos();
        let distance = f64::from(front);
        let scaled = |length: f64| length as i32;
        let outer = [
            (scaled(distance * sin * roundness), front),
            (scaled(distance * roundness), scaled(distance * sin)),
            (scaled(distance * cos * roundness), scaled(distance * cos)),
        ];
        let hole = f64::from(front - length);
        let inner = [sin, cos].map(|ratio| {
            let across = distance * ratio;
            (hole > across).then(|| {
                let down = (hole * hole - across * across).sqrt();
                (scaled(roundness * across + 1.0), scaled(down + 1.0))
            })
        });
        Self { center, outer, inner }
    }

    /// 区間の区切りになる列。
    pub fn edges(&self) -> impl Iterator<Item = i32> {
        let center = self.center.0;
        self.outer
            .iter()
            .flat_map(move |(across, _)| [center - across - 1, center + across + 1])
    }

    /// `y` 行目の、`first` 列目から `end` 列目までの区間の状態。
    pub fn cover(&self, y: i32, (first, end): (i32, i32)) -> Cover {
        let (left, right) = (first - self.center.0, end - self.center.0);
        let down = (y - self.center.1).abs();
        let touches = |&(across, height): &Extent| down <= height && left <= across && right >= -across;
        if !self.outer.iter().any(touches) {
            return Cover::Outside;
        }
        let holds = |&(across, height): &Extent| down <= height && left >= -across && right <= across;
        if self.inner.iter().flatten().any(holds) {
            Cover::Passed
        } else {
            Cover::Touched
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_by_rectangles() {
        let span = Span::new((100, 100), 50, 10, 1.0);
        // 円の外でも、長方形にかかる区間は対象になる。
        assert!(matches!(span.cover(50, (125, 128)), Cover::Touched));
        assert!(matches!(span.cover(49, (125, 128)), Cover::Outside));
        assert!(matches!(span.cover(100, (90, 110)), Cover::Passed));
        assert_eq!(span.edges().min(), Some(49));
    }
}
