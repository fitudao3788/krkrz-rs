//! ハッチの模様。GDI+ が描くものと同じ形にする。

/// `HatchStyle` の番号ごとの、8×8 の模様。上の行の左端が最上位のビットになる。
const PATTERNS: [u64; 53] = [
    0xff00_0000_0000_0000,
    0x8080_8080_8080_8080,
    0x8040_2010_0804_0201,
    0x0102_0408_1020_4080,
    0xff80_8080_8080_8080,
    0x8142_2418_1824_4281,
    0x8000_0000_0800_0000,
    0x8000_0800_8000_0800,
    0x8800_2200_8800_2200,
    0x8822_8822_8822_8822,
    0xaa44_aa11_aa44_aa11,
    0xaa55_aa51_aa55_aa15,
    0xaa55_aa55_aa55_aa55,
    0xee55_bb55_ee55_bb55,
    0x77dd_77dd_77dd_77dd,
    0x77ff_ddff_77ff_ddff,
    0xefff_feff_efff_feff,
    0xffff_fff7_ffff_ff7f,
    0x8844_2211_8844_2211,
    0x1122_4488_1122_4488,
    0xcc66_3399_cc66_3399,
    0x3366_cc99_3366_cc99,
    0xc1e0_7038_1c0e_0783,
    0x8307_0e1c_3870_e0c1,
    0x8888_8888_8888_8888,
    0xff00_0000_ff00_0000,
    0x5555_5555_5555_5555,
    0xff00_ff00_ff00_ff00,
    0xcccc_cccc_cccc_cccc,
    0xffff_0000_ffff_0000,
    0x0000_8844_2211_0000,
    0x0000_1122_4488_0000,
    0xf000_0000_0f00_0000,
    0x8080_8080_0808_0808,
    0x8008_4002_1001_2004,
    0xb130_031b_d8c0_0c8d,
    0x8142_2418_8142_2418,
    0x0018_25c0_0018_25c0,
    0x0102_0408_1824_4281,
    0xff80_8080_ff08_0808,
    0x8854_2245_8814_2251,
    0xaa55_aa55_f0f0_f0f0,
    0x0010_0810_0080_0180,
    0xaa00_8000_8000_8000,
    0x8000_2200_0800_2200,
    0x0384_4830_0c02_0101,
    0xff66_ff99_ff66_ff99,
    0x7789_8f8f_7798_f8f8,
    0xff88_8888_ff88_8888,
    0x9966_6699_9966_6699,
    0xf0f0_f0f0_0f0f_0f0f,
    0x8244_2810_2844_8201,
    0x1038_7cfe_7c38_1000,
];
/// 斜めの線の縁をなめらかにする、`HatchStyle` の番号。
const SMOOTH: [usize; 3] = [2, 3, 5];
/// なめらかな線の、中心と両隣の濃さ。
const SMOOTH_LEVELS: [u32; 2] = [233, 63];

/// 前景の濃さ (0〜255)。番号が範囲の外なら `None`。
pub fn level(style: i64, x: i32, y: i32) -> Option<u32> {
    let style = usize::try_from(style).ok()?;
    let pattern = PATTERNS.get(style)?;
    let is_drawn = |x: i32| pattern >> (63 - (y & 7) * 8 - (x & 7)) & 1 != 0;
    let is_smooth = SMOOTH.contains(&style);
    Some(match is_drawn(x) {
        true if is_smooth => SMOOTH_LEVELS[0],
        true => 255,
        false if is_smooth && (is_drawn(x - 1) || is_drawn(x + 1)) => SMOOTH_LEVELS[1],
        false => 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_patterns() {
        let row = |style, y| std::array::from_fn(|x| level(style, x as i32, y).unwrap());
        assert_eq!(row(0, 8), [255; 8]);
        assert_eq!(row(2, 0), [233, 63, 0, 0, 0, 0, 0, 63]);
        assert_eq!(row(5, 3), [0, 0, 63, 233, 233, 63, 0, 0]);
        assert_eq!(row(35, 1), [0, 0, 255, 255, 0, 0, 0, 0]);
        assert_eq!(level(53, 0, 0), None);
    }
}
