//! ウィンドウの中で、縦横の比を保って画像を置く位置。メニューバーがあれば、画像のすぐ上に置く。

use krkrz_core::platform::Zoom;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Placement {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

impl Placement {
    /// `bar` は、メニューバーの高さ。画像と違い、拡大も縮小もしない。
    pub fn fit(window: (u32, u32), picture: (usize, usize), bar: usize, zoom: Zoom) -> Self {
        let (window_width, window_height) = (f64::from(window.0), f64::from(window.1));
        let (picture_width, picture_height) = (picture.0.max(1) as f64, picture.1.max(1) as f64);
        let bar = bar as f64;
        let scale = {
            let (across, down) = (
                window_width / picture_width,
                (window_height - bar).max(0.0) / picture_height,
            );
            let (inner, outer) = (across.min(down), across.max(down));
            match zoom {
                Zoom::Between(ratio) => inner + (outer - inner) * ratio,
                Zoom::Fixed(scale) => scale,
            }
        };
        let (width, height) = (picture_width * scale, picture_height * scale);
        Self {
            left: ((window_width - width) / 2.0).round(),
            top: ((window_height - height - bar) / 2.0).round() + bar,
            width,
            height,
            scale,
        }
    }

    /// はみ出して見えない部分の、左と上の画素数。`bar` は、画像の上にあるメニューバーの高さ。
    pub fn cropped(self, bar: usize) -> (i32, i32) {
        let hidden = |edge: f64| (-edge).max(0.0) as i32;
        (hidden(self.left), hidden(self.top - bar as f64))
    }

    /// `height` の高さで見える範囲に `bottom` が入るように、上にずらす。
    pub fn raised(mut self, height: f64, bottom: i32) -> Self {
        let excess = f64::from(bottom) * self.scale + self.top - height;
        self.top -= excess.max(0.0);
        self
    }

    pub fn to_picture(self, x: f64, y: f64) -> (i32, i32) {
        if self.scale <= 0.0 {
            return (0, 0);
        }
        (
            ((x - self.left) / self.scale).floor() as i32,
            ((y - self.top) / self.scale).floor() as i32,
        )
    }

    pub fn to_window(self, x: i32, y: i32) -> (f64, f64) {
        (
            (f64::from(x) + 0.5) * self.scale + self.left,
            (f64::from(y) + 0.5) * self.scale + self.top,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INNER: Zoom = Zoom::Between(0.0);

    #[test]
    fn crops_an_outer_fit() {
        let place = |zoom| Placement::fit((2000, 720), (1280, 720), 0, zoom);
        let outer = place(Zoom::Between(1.0));
        assert_eq!((outer.left, outer.width, outer.height), (0.0, 2000.0, 1125.0));
        assert_eq!(outer.cropped(0), (0, 203));
        assert_eq!(place(Zoom::Fixed(1.0)), place(INNER));
        assert_eq!(place(Zoom::Fixed(0.5)).left, 680.0);
    }

    #[test]
    fn leaves_equal_bars() {
        let wide = Placement::fit((2000, 720), (1280, 720), 0, INNER);
        assert_eq!(
            (wide.left, wide.top, wide.width, wide.height),
            (360.0, 0.0, 1280.0, 720.0)
        );
        let tall = Placement::fit((640, 720), (1280, 720), 0, INNER);
        assert_eq!(
            (tall.left, tall.top, tall.width, tall.height),
            (0.0, 180.0, 640.0, 360.0)
        );
    }

    #[test]
    fn converts_positions_both_ways() {
        let placement = Placement::fit((1920, 1200), (1280, 720), 0, INNER);
        for position in [(0, 0), (1279, 719), (640, 100)] {
            let (x, y) = placement.to_window(position.0, position.1);
            assert_eq!(placement.to_picture(x, y), position);
        }
        assert_eq!(placement.to_picture(0.0, 0.0), (0, -40));
    }

    #[test]
    fn puts_the_menu_bar_above() {
        let placement = Placement::fit((1280, 746), (1280, 720), 26, INNER);
        assert_eq!((placement.top, placement.height), (26.0, 720.0));
        assert_eq!(placement.to_picture(5.0, 0.0), (5, -26));
        let doubled = Placement::fit((2560, 1466), (1280, 720), 26, INNER);
        assert_eq!((doubled.top, doubled.scale), (26.0, 2.0));
    }

    #[test]
    fn rises_above_the_keyboard() {
        let placement = Placement::fit((1280, 720), (1280, 720), 0, INNER);
        assert_eq!(placement.raised(300.0, 400).to_window(0, 400).1, 300.5);
        assert_eq!(placement.raised(300.0, 200), placement);
    }

    #[test]
    fn survives_minimized_window() {
        assert_eq!(
            Placement::fit((0, 0), (1280, 720), 0, INNER).to_picture(5.0, 5.0),
            (0, 0)
        );
    }
}
