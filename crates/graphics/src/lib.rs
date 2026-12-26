//! 画像の合成と読み込み。計算式は吉里吉里Z の描画処理 (krkrz, 修正 BSD ライセンス) に合わせている。
//!
//! 画素は `0xAARRGGBB`。

pub mod affine;
pub mod blend;
pub mod bmp;
pub mod color_map;
pub mod effects;
pub mod fill;
pub mod filter;
mod image;
pub mod jpeg_xr;
pub mod load;
pub mod mesh;
pub mod pile;
pub mod psd;
pub mod simd;
pub mod stretch;
pub mod tables;
pub mod tlg;
pub mod tlg_encode;
pub mod transition;

pub use affine::Matrix;
pub use blend::{Blend, Method};
pub use image::{Bitmap, Image, Mask, Rect};
pub use load::{Picture, PixelMode};
