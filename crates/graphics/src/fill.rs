//! 単色での塗りつぶし。

use crate::{
    Bitmap, Rect,
    blend::{add_alpha_on_add_alpha, mix, premultiply},
    tables::OPACITY,
};

const MAIN: u32 = 0x00ff_ffff;
const ALPHA: u32 = 0xff00_0000;

impl Bitmap {
    fn update(&mut self, area: Rect, f: impl Fn(u32) -> u32 + Sync + Send) {
        self.for_each_row(area, |_, line| {
            line.iter_mut().for_each(|pixel| *pixel = f(*pixel))
        });
    }

    /// 不透明度は変えずに色を塗る。
    pub fn fill_color(&mut self, area: Rect, color: u32, opacity: i32) {
        match opacity {
            0 => {}
            255 => self.update(area, |pixel| pixel & ALPHA | color & MAIN),
            _ => {
                let opacity = opacity as u32;
                let channel = |pixel: u32, mask: u32| {
                    ((pixel & mask) * (255 - opacity) + (color & mask) * opacity) >> 8 & mask
                };
                self.update(area, |pixel| {
                    pixel & ALPHA | channel(pixel, 0xff00ff) | channel(pixel, 0xff00)
                });
            }
        }
    }

    pub fn fill_alpha(&mut self, area: Rect, alpha: u8) {
        self.update(area, |pixel| pixel & MAIN | u32::from(alpha) << 24);
    }

    /// 透明度を持つ画像に色を重ねる。
    pub fn fill_over(&mut self, area: Rect, color: u32, opacity: i32) {
        if opacity == 255 {
            return self.fill(area, color | ALPHA);
        }
        let opacity = opacity as u32;
        let ratio = &*OPACITY.ratio;
        self.update(area, |pixel| {
            let alpha = pixel >> 24;
            let ratio = ratio[(opacity << 8 | alpha) as usize & 0xffff];
            mix(pixel, color, u32::from(ratio)) | (255 - (((255 - alpha) * (255 - opacity)) >> 8)) << 24
        });
    }

    /// 不透明度を掛けた画像に色を重ねる。
    pub fn fill_over_add_alpha(&mut self, area: Rect, color: u32, opacity: i32) {
        if opacity == 255 {
            return self.fill(area, color | ALPHA);
        }
        let color = premultiply(color & MAIN | (opacity as u32) << 24);
        self.update(area, |pixel| add_alpha_on_add_alpha(pixel, color));
    }

    /// 不透明度を `strength / 255` だけ取り除く。
    pub fn remove_opacity(&mut self, area: Rect, strength: i32) {
        let rest = (255 - strength.clamp(0, 255)) as u32;
        if rest == 0 {
            return self.fill_alpha(area, 0);
        }
        self.update(area, |pixel| pixel & MAIN | ((pixel >> 24) * rest) << 16 & ALPHA);
    }
}
