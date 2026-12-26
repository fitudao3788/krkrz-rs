//! `mode` が `vomMixer` のときの、動画の色の調整と、上に重ねる画像。

use krkrz_graphics::{Bitmap, Blend, Method, Rect};

/// 動画の色の調整。初期値では何も変えない。
#[derive(Clone, Copy, PartialEq)]
pub struct Colors {
    pub contrast: f64,
    pub brightness: f64,
    /// 角度。
    pub hue: f64,
    pub saturation: f64,
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            contrast: 1.0,
            brightness: 0.0,
            hue: 0.0,
            saturation: 1.0,
        }
    }
}

impl Colors {
    /// 明るさと色の差に分けて調整する。
    pub fn apply(&self, image: &mut Bitmap) {
        if *self == Self::default() {
            return;
        }
        let (sine, cosine) = (
            self.hue.to_radians().sin() * self.saturation,
            self.hue.to_radians().cos() * self.saturation,
        );
        for pixel in image.pixels_mut() {
            let [blue, green, red, alpha] = pixel.to_le_bytes();
            let (red, green, blue) = (f64::from(red), f64::from(green), f64::from(blue));
            let luminance = 0.299 * red + 0.587 * green + 0.114 * blue;
            let (u, v) = (0.492 * (blue - luminance), 0.877 * (red - luminance));
            let (u, v) = (u * cosine + v * sine, v * cosine - u * sine);
            let luminance = luminance * self.contrast + self.brightness;
            let red = luminance + v / 0.877;
            let blue = luminance + u / 0.492;
            let green = (luminance - 0.299 * red - 0.114 * blue) / 0.587;
            *pixel = u32::from_le_bytes([blue as u8, green as u8, red as u8, alpha]);
        }
    }
}

pub struct Mixer {
    pub colors: Colors,
    /// 動画の不透明度。0 から 1。
    pub movie_opacity: f64,
    /// 動画の後ろの色。
    pub background: u32,
    /// 動画の上に重ねる画像と、動画の表示範囲の中での場所。
    pub overlay: Option<(Bitmap, Rect)>,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            colors: Colors::default(),
            movie_opacity: 1.0,
            background: 0,
            overlay: None,
        }
    }
}

impl Mixer {
    /// `movie` を `screen` の `area` に描く。
    pub fn draw(&self, screen: &mut Bitmap, area: Rect, mut movie: Bitmap) {
        self.colors.apply(&mut movie);
        let clip = screen.bounds();
        let opacity = (self.movie_opacity.clamp(0.0, 1.0) * 255.0) as i32;
        if opacity < 255 {
            screen.fill(area.intersect(&clip), 0xff00_0000 | self.background);
        }
        screen.draw_stretched(
            clip,
            area,
            &movie,
            movie.bounds(),
            Blend::new(Method::Copy, opacity, false),
            2,
            0.0,
        );
        if let Some((image, place)) = &self.overlay {
            let place = place.offset(area.left, area.top);
            screen.draw_stretched(
                clip,
                place,
                image,
                image.bounds(),
                Blend::new(Method::Alpha, 255, false),
                0,
                0.0,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjusts_colors() {
        let changed = |colors: Colors, pixel: u32| {
            let mut image = Bitmap::new(1, 1, pixel);
            colors.apply(&mut image);
            image.pixels()[0]
        };
        assert_eq!(
            changed(
                Colors {
                    brightness: 100.0,
                    ..Default::default()
                },
                0xff00_0000
            ),
            0xff64_6464
        );
        assert_eq!(
            changed(
                Colors {
                    saturation: 0.0,
                    ..Default::default()
                },
                0xffff_0000
            ),
            0xff4c_4c4c
        );
        // 半回転させると、反対の色になる。
        let [blue, green, red, _] = changed(
            Colors {
                hue: 180.0,
                ..Default::default()
            },
            0xff80_4040,
        )
        .to_le_bytes();
        assert!(red < green && red < blue);
    }
}
