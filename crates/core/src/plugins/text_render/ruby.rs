//! 読みがなを、親の文字に割り当てる。

use krkrz_tjs2::Str;

#[derive(Clone)]
pub struct Ruby {
    pub text: Str,
    /// 親の文字の始まりからの、行に沿った位置。
    pub along: f64,
    pub length: f64,
    pub size: f64,
    /// 親の文字の上端から、読みがなの上端までの高さ。
    pub height: f64,
    /// 1 文字だけにかかる読みか。
    pub is_whole: bool,
}

/// 親の文字の始まりと幅。
pub type Parent = (f64, f64);

/// `parts` は読みがなの 1 文字ずつの幅。それぞれの、親の番号と、親からの位置を返す。
///
/// 両端の余白を保って等間隔に並べ、入りきらなければ、詰めて中央に置く。
pub fn distribute(parts: &[f64], parents: &[Parent]) -> Vec<(usize, f64)> {
    let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
        return Vec::new();
    };
    let (Some(first_parent), Some(last_parent)) = (parents.first(), parents.last()) else {
        return Vec::new();
    };
    let mut start = first_parent.0 + (first_parent.1 - first) / 2.0;
    let mut gap = 0.0;
    if parts.len() > 1 {
        let end = last_parent.0 + (last_parent.1 + last) / 2.0;
        let space = end - start - parts.iter().sum::<f64>();
        gap = space.max(0.0) / (parts.len() - 1) as f64;
        start += space.min(0.0) / 2.0;
    }
    let mut parent = 0;
    let mut placed = Vec::with_capacity(parts.len());
    for width in parts {
        let (left, parent_width) = parents[parent];
        let is_past = start + width / 2.0 > left + parent_width;
        if is_past && parent + 1 < parents.len() {
            parent += 1;
        }
        placed.push((parent, start - parents[parent].0));
        start += width + gap;
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARENTS: [Parent; 3] = [(0.0, 20.0), (20.0, 20.0), (40.0, 20.0)];

    #[test]
    fn spreads_over_parents() {
        assert_eq!(distribute(&[8.0], &PARENTS), [(0, 6.0)]);
        assert_eq!(distribute(&[8.0; 3], &PARENTS), [(0, 6.0), (1, 6.0), (2, 6.0)]);
        assert_eq!(
            distribute(&[8.0; 3], &PARENTS[..2]),
            [(0, 6.0), (0, 16.0), (1, 6.0)]
        );
    }

    #[test]
    fn packs_when_too_wide() {
        let expected = [(0, 4.0), (0, 12.0), (1, 0.0), (1, 8.0)];
        assert_eq!(distribute(&[8.0; 4], &PARENTS[..2]), expected);
    }
}
