//! 除算を避けるための表。

use std::sync::LazyLock;

type Square = Box<[u8; 0x10000]>;

fn square(value: impl Fn(usize, usize) -> u8) -> Square {
    let mut table: Square = vec![0; 0x10000]
        .into_boxed_slice()
        .try_into()
        .expect("大きさは同じ");
    for (index, entry) in table.iter_mut().enumerate() {
        *entry = value(index >> 8, index & 0xff);
    }
    table
}

/// 透明度を持つ画像どうしを重ねるときの表。添字は `重ねる側の不透明度 << 8 | 下の不透明度`。
pub struct OpacityTables {
    /// 色を混ぜる割合。
    pub ratio: Square,
    /// 重ねた後の不透明度。
    pub result: Square,
    /// 下位 8 ビットに `ratio`、上位に `result`。32 ビットずつ読めるよう、最後に 1 つ余分がある。
    pub both: Box<[u16]>,
}

pub static OPACITY: LazyLock<OpacityTables> = LazyLock::new(|| {
    let ratio = square(|source, dest| {
        if dest == 0 {
            return 255;
        }
        let (dest, source) = ((dest as f64 / 255.0) as f32, (source as f64 / 255.0) as f32);
        let ratio = source / dest;
        let ratio = ratio / (1.0 - f64::from(source) + f64::from(ratio)) as f32;
        (ratio * 255.0) as u8
    });
    let result = square(|source, dest| (255 - (255 - dest) * (255 - source) / 255) as u8);
    let both = ratio
        .iter()
        .zip(&*result)
        .map(|(ratio, result)| u16::from_le_bytes([*ratio, *result]))
        .chain([0])
        .collect();
    OpacityTables { ratio, result, both }
});

/// 不透明度を掛けた色を元に戻す表。添字は `不透明度 << 8 | 色`。
pub static DIVIDE: LazyLock<Square> = LazyLock::new(|| {
    square(|alpha, color| {
        (color * 255)
            .checked_div(alpha)
            .map_or(0, |value| value.min(255) as u8)
    })
});

/// 添字は `重ねる側 << 8 | 下`。
pub static SOFT_LIGHT: LazyLock<Square> = LazyLock::new(|| {
    square(|source, dest| {
        let exponent = if source >= 128 {
            128.0 / source as f64
        } else {
            (1.0 - source as f64 / 255.0) / 0.5
        };
        ((dest as f64 / 255.0).powf(exponent) * 255.0) as u8
    })
});

pub static COLOR_DODGE: LazyLock<Square> = LazyLock::new(|| {
    square(|source, dest| {
        if 255 - source <= dest {
            255
        } else {
            (dest * 255 / (255 - source)) as u8
        }
    })
});

pub static COLOR_BURN: LazyLock<Square> = LazyLock::new(|| {
    square(|source, dest| {
        if source <= 255 - dest {
            0
        } else {
            (255 - (255 - dest) * 255 / source) as u8
        }
    })
});

/// `65536 / x`
pub static RECIPROCAL: LazyLock<[u32; 256]> =
    LazyLock::new(|| std::array::from_fn(|value| if value == 0 { 65536 } else { 65536 / value as u32 }));
