//! 明るさと色の差で表された画像を、画素に直す。

use krkrz_graphics::Bitmap;
use rayon::prelude::*;

/// 縦横とも半分の大きさの色の差を持つ画像。それぞれ、1 行の長さを添える。
pub struct Planes<'a> {
    pub width: usize,
    pub height: usize,
    pub luma: (&'a [u8], usize),
    pub blue: (&'a [u8], usize),
    pub red: (&'a [u8], usize),
}

/// 変換の係数。小数を 256 倍してある。
#[derive(Clone, Copy)]
pub struct Matrix {
    red_from_red: i32,
    green_from_blue: i32,
    green_from_red: i32,
    blue_from_blue: i32,
}

/// 標準の解像度の動画のもの。
pub const BT601: Matrix = Matrix {
    red_from_red: 409,
    green_from_blue: -100,
    green_from_red: -208,
    blue_from_blue: 516,
};
/// 高い解像度の動画のもの。
pub const BT709: Matrix = Matrix {
    red_from_red: 459,
    green_from_blue: -55,
    green_from_red: -136,
    blue_from_blue: 541,
};

pub fn to_bitmap(planes: &Planes, matrix: Matrix) -> Bitmap {
    let (width, height) = (planes.width, planes.height);
    let mut pixels = vec![0; width * height];
    pixels
        .par_chunks_mut(width)
        .enumerate()
        .with_min_len(16)
        .for_each(|(row, pixels)| {
            let luma = &planes.luma.0[row * planes.luma.1..][..width];
            let half = width.div_ceil(2);
            let blue = &planes.blue.0[row / 2 * planes.blue.1..][..half];
            let red = &planes.red.0[row / 2 * planes.red.1..][..half];
            for ((pixels, luma), (&blue, &red)) in
                pixels.chunks_mut(2).zip(luma.chunks(2)).zip(blue.iter().zip(red))
            {
                let (blue, red) = (i32::from(blue) - 128, i32::from(red) - 128);
                let to_red = matrix.red_from_red * red;
                let to_green = matrix.green_from_blue * blue + matrix.green_from_red * red;
                let to_blue = matrix.blue_from_blue * blue;
                for (pixel, &luma) in pixels.iter_mut().zip(luma) {
                    let luma = 298 * (i32::from(luma) - 16) + 128;
                    let channel = |chroma: i32| ((luma + chroma) >> 8).clamp(0, 255) as u32;
                    *pixel = 0xff00_0000 | channel(to_red) << 16 | channel(to_green) << 8 | channel(to_blue);
                }
            }
        });
    Bitmap::from_pixels(width as i32, height as i32, pixels)
}
