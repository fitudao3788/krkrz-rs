//! 色の混ぜ方と、画像の重ね方。

use crate::{Bitmap, Rect};

pub type Color = [f32; 3];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Darken,
    Multiply,
    ColorBurn,
    LinearBurn,
    DarkerColor,
    Lighten,
    Screen,
    ColorDodge,
    LinearDodge,
    LighterColor,
    Overlay,
    SoftLight,
    HardLight,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

/// レイヤーでの名前と、効果やシェイプでの短い名前、長い名前。
const NAMES: [(Mode, &[u8; 4], &[u8], &str); 25] = [
    (Mode::Darken, b"dark", b"Drkn", "darken"),
    (Mode::Multiply, b"mul ", b"Mltp", "multiply"),
    (Mode::ColorBurn, b"idiv", b"CBrn", "colorBurn"),
    (Mode::LinearBurn, b"lbrn", b"linearBurn", "linearBurn"),
    (Mode::DarkerColor, b"dkCl", b"darkerColor", "darkerColor"),
    (Mode::Lighten, b"lite", b"Lghn", "lighten"),
    (Mode::Screen, b"scrn", b"Scrn", "screen"),
    (Mode::ColorDodge, b"div ", b"CDdg", "colorDodge"),
    (Mode::LinearDodge, b"lddg", b"linearDodge", "linearDodge"),
    (Mode::LighterColor, b"lgCl", b"lighterColor", "lighterColor"),
    (Mode::Overlay, b"over", b"Ovrl", "overlay"),
    (Mode::SoftLight, b"sLit", b"SftL", "softLight"),
    (Mode::HardLight, b"hLit", b"HrdL", "hardLight"),
    (Mode::VividLight, b"vLit", b"vividLight", "vividLight"),
    (Mode::LinearLight, b"lLit", b"linearLight", "linearLight"),
    (Mode::PinLight, b"pLit", b"pinLight", "pinLight"),
    (Mode::HardMix, b"hMix", b"hardMix", "hardMix"),
    (Mode::Difference, b"diff", b"Dfrn", "difference"),
    (Mode::Exclusion, b"smud", b"Xclu", "exclusion"),
    (Mode::Subtract, b"fsub", b"blendSubtraction", "blendSubtraction"),
    (Mode::Divide, b"fdiv", b"blendDivide", "blendDivide"),
    (Mode::Hue, b"hue ", b"H   ", "hue"),
    (Mode::Saturation, b"sat ", b"Strt", "saturation"),
    (Mode::Color, b"colr", b"Clr ", "color"),
    (Mode::Luminosity, b"lum ", b"Lmns", "luminosity"),
];

fn dodge(below: f32, above: f32) -> f32 {
    if above >= 1.0 {
        1.0
    } else {
        (below / (1.0 - above)).min(1.0)
    }
}

fn burn(below: f32, above: f32) -> f32 {
    if above <= 0.0 {
        0.0
    } else {
        1.0 - ((1.0 - below) / above).min(1.0)
    }
}

fn hard_light(below: f32, above: f32) -> f32 {
    if above <= 0.5 {
        2.0 * above * below
    } else {
        1.0 - 2.0 * (1.0 - above) * (1.0 - below)
    }
}

pub fn largest(color: Color) -> f32 {
    color[0].max(color[1]).max(color[2])
}

pub fn smallest(color: Color) -> f32 {
    color[0].min(color[1]).min(color[2])
}

fn luminosity([red, green, blue]: Color) -> f32 {
    0.3 * red + 0.59 * green + 0.11 * blue
}

/// 色合いを保って、明るさを変える。
pub fn with_luminosity(color: Color, target: f32) -> Color {
    let change = target - luminosity(color);
    let mut color = color.map(|value| value + change);
    let middle = luminosity(color);
    let (low, high) = (smallest(color), largest(color));
    if low < 0.0 && middle - low > 1e-6 {
        color = color.map(|value| middle + (value - middle) * middle / (middle - low));
    }
    if high > 1.0 && high - middle > 1e-6 {
        color = color.map(|value| middle + (value - middle) * (1.0 - middle) / (high - middle));
    }
    color
}

fn saturation(color: Color) -> f32 {
    largest(color) - smallest(color)
}

fn with_saturation(color: Color, target: f32) -> Color {
    let (low, range) = (smallest(color), saturation(color));
    if range <= 0.0 {
        return [0.0; 3];
    }
    color.map(|value| (value - low) * target / range)
}

impl Mode {
    /// レイヤーに書かれている名前から。知らないものは通常にする。
    pub fn from_key(key: &[u8; 4]) -> Self {
        let mode = NAMES.iter().find(|(_, name, ..)| *name == key);
        mode.map_or(Self::Normal, |(mode, ..)| *mode)
    }

    pub fn from_name(name: &[u8]) -> Self {
        let mode = NAMES
            .iter()
            .find(|(_, _, short, long)| *short == name || long.as_bytes() == name);
        mode.map_or(Self::Normal, |(mode, ..)| *mode)
    }

    pub fn mix(self, below: Color, above: Color) -> Color {
        let each = |mix: fn(f32, f32) -> f32| std::array::from_fn(|index| mix(below[index], above[index]));
        match self {
            Self::Normal => above,
            Self::Darken => each(f32::min),
            Self::Multiply => each(|below, above| below * above),
            Self::ColorBurn => each(|below, above| if below >= 1.0 { 1.0 } else { burn(below, above) }),
            Self::LinearBurn => each(|below, above| (below + above - 1.0).max(0.0)),
            Self::Lighten => each(f32::max),
            Self::Screen => each(|below, above| below + above - below * above),
            Self::ColorDodge => each(|below, above| if below <= 0.0 { 0.0 } else { dodge(below, above) }),
            Self::LinearDodge => each(|below, above| (below + above).min(1.0)),
            Self::Overlay => each(|below, above| hard_light(above, below)),
            Self::SoftLight => each(|below, above| {
                if above <= 0.5 {
                    2.0 * below * above + below * below * (1.0 - 2.0 * above)
                } else {
                    2.0 * below * (1.0 - above) + below.sqrt() * (2.0 * above - 1.0)
                }
            }),
            Self::HardLight => each(hard_light),
            Self::VividLight => each(|below, above| {
                if above <= 0.5 {
                    burn(below, 2.0 * above)
                } else {
                    dodge(below, 2.0 * (above - 0.5))
                }
            }),
            Self::LinearLight => each(|below, above| (below + 2.0 * above - 1.0).clamp(0.0, 1.0)),
            Self::PinLight => each(|below, above| {
                if above <= 0.5 {
                    below.min(2.0 * above)
                } else {
                    below.max(2.0 * above - 1.0)
                }
            }),
            Self::HardMix => each(|below, above| if below + above >= 1.0 { 1.0 } else { 0.0 }),
            Self::Difference => each(|below, above| (below - above).abs()),
            Self::Exclusion => each(|below, above| below + above - 2.0 * below * above),
            Self::Subtract => each(|below, above| (below - above).max(0.0)),
            Self::Divide => each(|below, above| {
                if above > 0.0 {
                    (below / above).min(1.0)
                } else if below > 0.0 {
                    1.0
                } else {
                    0.0
                }
            }),
            Self::DarkerColor if luminosity(above) < luminosity(below) => above,
            Self::LighterColor if luminosity(above) > luminosity(below) => above,
            Self::DarkerColor | Self::LighterColor => below,
            Self::Hue => with_luminosity(with_saturation(above, saturation(below)), luminosity(below)),
            Self::Saturation => with_luminosity(with_saturation(below, saturation(above)), luminosity(below)),
            Self::Color => with_luminosity(above, luminosity(below)),
            Self::Luminosity => with_luminosity(below, luminosity(above)),
        }
    }

    /// 重ねても下の色が変わらない色。塗りの不透明度の効き方が特別なものだけにある。
    pub fn neutral(self) -> Option<f32> {
        match self {
            Self::LinearBurn | Self::ColorBurn => Some(1.0),
            Self::LinearDodge | Self::ColorDodge | Self::Difference => Some(0.0),
            Self::VividLight | Self::LinearLight => Some(0.5),
            _ => None,
        }
    }
}

pub fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// 画素を、色と不透明度に分ける。
pub fn unpack(pixel: u32) -> (Color, f32) {
    let [alpha, color @ ..] = pixel.to_be_bytes();
    (
        color.map(|value| f32::from(value) / 255.0),
        f32::from(alpha) / 255.0,
    )
}

pub fn pack(color: Color, alpha: f32) -> u32 {
    let [red, green, blue] = color.map(to_byte);
    u32::from_be_bytes([to_byte(alpha), red, green, blue])
}

/// 画像の重ね方。
#[derive(Clone, Copy, Debug)]
pub struct Paint {
    pub mode: Mode,
    pub opacity: f32,
    /// 塗りの不透明度。
    pub fill: f32,
    /// 下に絵のあるところにだけ描き、下の不透明度を変えない。
    pub is_atop: bool,
}

impl Paint {
    pub fn new(mode: Mode, opacity: f32) -> Self {
        Self {
            mode,
            opacity,
            fill: 1.0,
            is_atop: false,
        }
    }

    pub fn atop(self) -> Self {
        Self {
            is_atop: true,
            ..self
        }
    }

    pub fn with_fill(self, fill: f32) -> Self {
        Self { fill, ..self }
    }

    /// `source` を `dest` の `place` に重ねる。`mask` は `source` と同じ大きさ。
    pub fn draw(self, dest: &mut Bitmap, source: &Bitmap, place: (i32, i32), mask: Option<&[u8]>) {
        let is_special = self.fill < 1.0 && (self.mode.neutral().is_some() || self.mode == Mode::HardMix);
        let paint = if is_special {
            self
        } else {
            self.with_fill(1.0).with_opacity(self.opacity * self.fill)
        };
        if paint.opacity <= 0.0 {
            return;
        }
        let area = source.bounds().offset(place.0, place.1).intersect(&dest.bounds());
        let start = (area.left - place.0) as usize;
        dest.for_each_row(area, |y, row| {
            let above = &source.row(y - place.1)[start..];
            let mask = mask.map(|mask| &mask[(y - place.1) as usize * source.width() as usize + start..]);
            for (index, (below, above)) in row.iter_mut().zip(above).enumerate() {
                let cover = mask.map_or(1.0, |mask| f32::from(mask[index]) / 255.0);
                *below = paint.pixel(*below, *above, cover);
            }
        });
    }

    fn with_opacity(self, opacity: f32) -> Self {
        Self {
            opacity: opacity.min(1.0),
            ..self
        }
    }

    fn pixel(self, below: u32, above: u32, cover: f32) -> u32 {
        let (mut color, alpha) = unpack(above);
        let alpha = alpha * self.opacity * cover;
        let (ground, base) = unpack(below);
        if alpha <= 0.0 || self.is_atop && base <= 0.0 {
            return below;
        }
        let mut mode = self.mode;
        if self.fill < 1.0 {
            if let Some(neutral) = mode.neutral() {
                color = color.map(|value| neutral + (value - neutral) * self.fill);
            } else {
                color = std::array::from_fn(|index| {
                    let value = ground[index] - self.fill * (1.0 - color[index]);
                    (value / (1.0 - self.fill).max(1e-6)).clamp(0.0, 1.0)
                });
                if self.fill <= 0.0 {
                    color = ground;
                }
                mode = Mode::Normal;
            }
        }
        if !self.is_atop && base <= 0.0 && mode == Mode::Normal {
            return pack(color, alpha);
        }
        let mixed = if mode == Mode::HardMix && base < 0.999 && !self.is_atop {
            std::array::from_fn(|index| {
                let is_full = ground[index] + color[index] * self.opacity >= 1.0 - 1e-6;
                if is_full { 1.0 } else { 0.0 }
            })
        } else {
            mode.mix(ground, color)
        };
        if self.is_atop {
            let color = std::array::from_fn(|index| alpha * mixed[index] + (1.0 - alpha) * ground[index]);
            return pack(color, base);
        }
        let total = alpha + base * (1.0 - alpha);
        let color = std::array::from_fn(|index| {
            let own = alpha * (1.0 - base) * color[index] + alpha * base * mixed[index];
            (own + (1.0 - alpha) * base * ground[index]) / total
        });
        pack(color, total)
    }
}

/// `amount` と `mask` の分だけ、`source` に近づける。大きさは同じ。
pub fn approach(dest: &mut Bitmap, source: &Bitmap, amount: f32, mask: Option<&[u8]>) {
    let (area, width) = (dest.bounds(), dest.width() as usize);
    dest.for_each_row(area, |y, row| {
        for (index, (pixel, target)) in row.iter_mut().zip(source.row(y)).enumerate() {
            let part = mask.map_or(1.0, |mask| f32::from(mask[y as usize * width + index]) / 255.0);
            let part = amount.clamp(0.0, 1.0) * part;
            if part <= 0.0 || pixel == target {
                continue;
            }
            let ((from, alpha), (to, goal)) = (unpack(*pixel), unpack(*target));
            let total = alpha + (goal - alpha) * part;
            let color = std::array::from_fn(|index| {
                let (from, to) = (from[index] * alpha, to[index] * goal);
                if total > 0.0 {
                    (from + (to - from) * part) / total
                } else {
                    0.0
                }
            });
            *pixel = pack(color, total);
        }
    });
}

/// 不透明度に `mask` を掛ける。
pub fn apply_mask(image: &mut Bitmap, mask: &[u8]) {
    for (pixel, value) in image.pixels_mut().iter_mut().zip(mask) {
        let alpha = ((*pixel >> 24) * u32::from(*value) + 127) / 255;
        *pixel = *pixel & 0xff_ffff | alpha << 24;
    }
}

pub fn alphas(image: &Bitmap) -> Vec<u8> {
    image.pixels().iter().map(|pixel| (pixel >> 24) as u8).collect()
}

/// 透明でない画素を囲む範囲。
pub fn content_area(image: &Bitmap) -> Rect {
    let mut area = Rect::default();
    for y in 0..image.height() {
        let is_shown = |pixel: &u32| pixel >> 24 != 0;
        let row = image.row(y);
        if let (Some(first), Some(last)) = (row.iter().position(is_shown), row.iter().rposition(is_shown)) {
            area = area.union(&Rect::new(first as i32, y, (last - first + 1) as i32, 1));
        }
    }
    area
}
