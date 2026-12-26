//! グラデーション。

use std::f64::consts::TAU;

use super::blend::to_byte;
use crate::{
    Bitmap, Rect,
    psd::{Descriptor, Item, composite::color::read_color},
};

/// 色や不透明度を決める点。
#[derive(Clone, Copy, Debug)]
pub struct Stop {
    /// 0 から 1。
    pub location: f64,
    /// 前の点との中間の色になる場所。
    pub midpoint: f64,
    pub values: [f64; 3],
}

/// 点の間の色の決め方。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Interpolation {
    #[default]
    Classic,
    Linear,
    Perceptual,
    Smooth,
}

#[derive(Clone, Debug)]
pub struct Gradient {
    /// 値は、色の決め方に合わせて直してある。
    colors: Vec<Stop>,
    alphas: Vec<Stop>,
    smoothness: f64,
    interpolation: Interpolation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Linear,
    Radial,
    Angle,
    Reflected,
    Diamond,
}

/// 範囲へのグラデーションの当て方。
#[derive(Clone, Debug)]
pub struct GradientFill {
    pub gradient: Gradient,
    pub style: Style,
    /// 度。
    pub angle: f64,
    pub scale: f64,
    pub is_reversed: bool,
    /// 範囲をレイヤーに合わせるか。
    pub is_aligned: bool,
    /// 範囲の大きさに対する、中心のずれ (%)。
    pub offset: (f64, f64),
}

pub fn to_linear(value: f64) -> f64 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub fn from_linear(value: f64) -> f64 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

type Matrix3 = [[f64; 3]; 3];

pub fn multiply(matrix: &Matrix3, values: [f64; 3]) -> [f64; 3] {
    matrix.map(|row| row[0] * values[0] + row[1] * values[1] + row[2] * values[2])
}

/// 見た目の変わり方が均等になる色空間 (Oklab)。
mod oklab {
    use super::{Matrix3, multiply};

    const TO_CONE: Matrix3 = [
        [0.412_221_470_8, 0.536_332_536_3, 0.051_445_992_9],
        [0.211_903_498_2, 0.680_699_545_1, 0.107_396_956_6],
        [0.088_302_461_9, 0.281_718_837_6, 0.629_978_700_5],
    ];
    const FROM_ROOT: Matrix3 = [
        [0.210_454_255_3, 0.793_617_785, -0.004_072_046_8],
        [1.977_998_495_1, -2.428_592_205, 0.450_593_709_9],
        [0.025_904_037_1, 0.782_771_766_2, -0.808_675_766],
    ];
    const TO_ROOT: Matrix3 = [
        [1.0, 0.396_337_777_4, 0.215_803_757_3],
        [1.0, -0.105_561_345_8, -0.063_854_172_8],
        [1.0, -0.089_484_177_5, -1.291_485_548],
    ];
    const FROM_CONE: Matrix3 = [
        [4.076_741_662_1, -3.307_711_591_3, 0.230_969_929_2],
        [-1.268_438_004_6, 2.609_757_401_1, -0.341_319_396_5],
        [-0.004_196_086_3, -0.703_418_614_7, 1.707_614_701],
    ];

    pub fn from_light(color: [f64; 3]) -> [f64; 3] {
        multiply(&FROM_ROOT, multiply(&TO_CONE, color).map(f64::cbrt))
    }

    pub fn to_light(color: [f64; 3]) -> [f64; 3] {
        multiply(&FROM_CONE, multiply(&TO_ROOT, color).map(|root| root.powi(3)))
    }
}

/// 端の傾きを `starts` と `ends` にした、滑らかな曲線。
fn hermite(along: f64, from: f64, to: f64, starts: f64, ends: f64) -> f64 {
    let (square, cube) = (along * along, along * along * along);
    (2.0 * cube - 3.0 * square + 1.0) * from
        + (cube - 2.0 * square + along) * starts
        + (3.0 * square - 2.0 * cube) * to
        + (cube - square) * ends
}

/// `location` を含む区間の、始まりの番号。端より外では、端の値。
fn segment(stops: &[Stop], location: f64) -> Result<usize, [f64; 3]> {
    let (first, last) = (stops[0], stops[stops.len() - 1]);
    if location <= first.location || stops.len() == 1 {
        return Err(first.values);
    }
    if location >= last.location {
        return Err(last.values);
    }
    Ok(stops[1..]
        .iter()
        .position(|stop| stop.location >= location)
        .unwrap_or(0))
}

fn sample(stops: &[Stop], location: f64, smoothness: f64) -> [f64; 3] {
    let index = match segment(stops, location) {
        Ok(index) => index,
        Err(values) => return values,
    };
    let (from, to) = (stops[index], stops[index + 1]);
    let span = to.location - from.location;
    let along = if span > 1e-9 {
        (location - from.location) / span
    } else {
        0.0
    };
    let midpoint = to.midpoint.clamp(0.001, 0.999);
    let along = if along <= midpoint {
        0.5 * along / midpoint
    } else {
        0.5 + 0.5 * (along - midpoint) / (1.0 - midpoint)
    };
    std::array::from_fn(|channel| {
        let value = |stop: &Stop| stop.values[channel];
        let (from, to) = (value(&from), value(&to));
        let straight = from + (to - from) * along;
        if smoothness <= 0.0 {
            return straight;
        }
        let before = index.checked_sub(1).map_or(from, |index| value(&stops[index]));
        let after = stops.get(index + 2).map_or(to, value);
        let curved = hermite(along, from, to, (to - before) / 2.0, (after - from) / 2.0);
        straight + (curved - straight) * smoothness
    })
}

/// 中間の色になる場所にも点を置いて、曲線でつなげるようにする。
fn with_middles(stops: &[Stop]) -> Vec<Stop> {
    let mut result = Vec::new();
    for (index, stop) in stops.iter().enumerate() {
        if let Some(before) = index.checked_sub(1).map(|index| stops[index]) {
            result.push(Stop {
                location: before.location + (stop.location - before.location) * stop.midpoint,
                midpoint: 0.5,
                values: std::array::from_fn(|channel| (before.values[channel] + stop.values[channel]) / 2.0),
            });
        }
        result.push(*stop);
    }
    result
}

fn sample_smooth(stops: &[Stop], location: f64) -> [f64; 3] {
    let index = match segment(stops, location) {
        Ok(index) => index,
        Err(values) => return values,
    };
    let (from, to, last) = (stops[index], stops[index + 1], stops.len() - 1);
    let span = to.location - from.location;
    if span <= 1e-9 {
        return to.values;
    }
    std::array::from_fn(|channel| {
        let chord = |index: usize| {
            let (from, to) = (stops[index], stops[index + 1]);
            let span = to.location - from.location;
            if span > 1e-9 {
                (to.values[channel] - from.values[channel]) / span
            } else {
                0.0
            }
        };
        let slope = |index: usize| match index {
            0 => chord(0) * 0.7,
            index if index == last => chord(last - 1) * 0.7,
            index => (chord(index - 1) + chord(index)) / 2.0,
        };
        let along = (location - from.location) / span;
        let (starts, ends) = (slope(index) * span, slope(index + 1) * span);
        hermite(along, from.values[channel], to.values[channel], starts, ends)
    })
}

impl Gradient {
    /// 色は 0 から 1 で渡す。
    pub fn classic(colors: Vec<Stop>, smoothness: f64) -> Self {
        Self::new(colors, Vec::new(), smoothness, Interpolation::Classic)
    }

    fn new(
        mut colors: Vec<Stop>,
        mut alphas: Vec<Stop>,
        smoothness: f64,
        interpolation: Interpolation,
    ) -> Self {
        for stops in [&mut colors, &mut alphas] {
            stops.sort_by(|one, other| one.location.total_cmp(&other.location));
        }
        for stop in &mut colors {
            stop.values = match interpolation {
                Interpolation::Classic => stop.values,
                Interpolation::Linear => stop.values.map(to_linear),
                Interpolation::Perceptual | Interpolation::Smooth => {
                    oklab::from_light(stop.values.map(to_linear))
                }
            };
        }
        if interpolation == Interpolation::Smooth {
            (colors, alphas) = (with_middles(&colors), with_middles(&alphas));
        }
        Self {
            colors,
            alphas,
            smoothness: smoothness.clamp(0.0, 1.0),
            interpolation,
        }
    }

    /// `info` は、グラデーションと、それを使う側の情報。
    fn read(info: &Descriptor) -> Option<Self> {
        let gradient = info.child("Grad")?;
        let stops = |name: &str, values: fn(&Descriptor) -> [f64; 3]| -> Vec<Stop> {
            let stops = gradient.list(name).iter().filter_map(Item::descriptor);
            stops
                .map(|stop| Stop {
                    location: stop.number("Lctn").unwrap_or(0.0) / 4096.0,
                    midpoint: stop.number("Mdpn").unwrap_or(50.0) / 100.0,
                    values: values(stop),
                })
                .collect()
        };
        let colors = stops("Clrs", |stop| {
            let color = if stop.choice("Type") == b"BckC" {
                [255; 3]
            } else {
                read_color(stop.child("Clr "))
            };
            color.map(|value| f64::from(value) / 255.0)
        });
        let alphas = stops("Trns", |stop| {
            [stop.number("Opct").unwrap_or(100.0) / 100.0, 0.0, 0.0]
        });
        let interpolation = match info.choice("gradientsInterpolationMethod") {
            b"Lnr " => Interpolation::Linear,
            b"Perc" => Interpolation::Perceptual,
            b"Smoo" => Interpolation::Smooth,
            _ => Interpolation::Classic,
        };
        let smoothness = gradient.number("Intr").unwrap_or(4096.0) / 4096.0;
        (!colors.is_empty()).then(|| Self::new(colors, alphas, smoothness, interpolation))
    }

    pub fn color(&self, location: f64) -> u32 {
        let location = location.clamp(0.0, 1.0);
        let sample = |stops: &[Stop]| {
            if self.interpolation == Interpolation::Smooth {
                sample_smooth(stops, location)
            } else {
                sample(stops, location, self.smoothness)
            }
        };
        let color = sample(&self.colors);
        let color = match self.interpolation {
            Interpolation::Classic => color,
            Interpolation::Linear => color.map(from_linear),
            Interpolation::Perceptual | Interpolation::Smooth => oklab::to_light(color).map(from_linear),
        };
        let alpha = if self.alphas.is_empty() {
            1.0
        } else {
            sample(&self.alphas)[0]
        };
        let [red, green, blue] = color.map(|value| to_byte(value as f32));
        u32::from_be_bytes([to_byte(alpha as f32), red, green, blue])
    }

    /// 等しい間隔で並べた色。
    pub fn table(&self) -> Vec<u32> {
        (0..TABLE)
            .map(|index| self.color(index as f64 / (TABLE - 1) as f64))
            .collect()
    }
}

const TABLE: usize = 1024;

pub fn table_index(location: f64) -> usize {
    (location.clamp(0.0, 1.0) * (TABLE - 1) as f64 + 0.5) as usize
}

impl GradientFill {
    pub fn read(info: &Descriptor, default_angle: f64) -> Option<Self> {
        let offset = info.child("Ofst");
        let along = |name| offset.and_then(|offset| offset.number(name)).unwrap_or(0.0);
        let scale = info.number("Scl ").unwrap_or(100.0) / 100.0;
        Some(Self {
            gradient: Gradient::read(info)?,
            style: match info.choice("Type") {
                b"Rdl " => Style::Radial,
                b"Angl" => Style::Angle,
                b"Rflc" => Style::Reflected,
                b"Dmnd" => Style::Diamond,
                _ => Style::Linear,
            },
            angle: info.number("Angl").unwrap_or(default_angle),
            scale: if scale > 0.0 { scale } else { 1.0 },
            is_reversed: info.flag("Rvrs").unwrap_or(false),
            is_aligned: info.flag("Algn").unwrap_or(true),
            offset: (along("Hrzn"), along("Vrtc")),
        })
    }

    /// `area` の画素を描く。`frame` は、グラデーションを当てる範囲の、左、上、右、下。
    pub fn draw(&self, area: Rect, frame: [f64; 4]) -> Bitmap {
        let (width, height) = ((frame[2] - frame[0]).max(1.0), (frame[3] - frame[1]).max(1.0));
        let center = (
            frame[0] + width * (0.5 + self.offset.0 / 100.0),
            frame[1] + height * (0.5 + self.offset.1 / 100.0),
        );
        // 中心を通る線の、範囲の中の長さ。
        let chord = |angle: f64| {
            let across = width / angle.cos().abs().max(1e-6);
            across.min(height / angle.sin().abs().max(1e-6)).max(1.0) * self.scale
        };
        let mut angle = self.angle.to_radians();
        let radius = chord(angle) / 2.0;
        let (mut middle, mut length) = (center, 2.0 * radius);
        if matches!(self.style, Style::Linear | Style::Reflected) {
            // 両端は、画素の境目にそろえる。
            let snap = |x: f64, y: f64| ((x + 1e-4).floor(), (y + 1e-4).floor());
            let reach = (angle.cos() * radius, -angle.sin() * radius);
            let end = snap(center.0 + reach.0, center.1 + reach.1);
            let is_linear = self.style == Style::Linear;
            let start = if is_linear {
                snap(center.0 - reach.0, center.1 - reach.1)
            } else {
                center
            };
            let along = (end.0 - start.0, end.1 - start.1);
            let distance = along.0.hypot(along.1);
            if distance >= 0.5 {
                angle = (-along.1).atan2(along.0);
                length = if is_linear { distance } else { 2.0 * distance };
                if is_linear {
                    middle = ((start.0 + end.0) / 2.0, (start.1 + end.1) / 2.0);
                }
            }
        }
        let direction = (angle.cos(), -angle.sin());
        let corner = (angle.cos() - angle.sin()) / 2.0;
        let table = self.gradient.table();
        let mut image = Bitmap::new(area.width(), area.height(), 0);
        image.for_each_row(image.bounds(), |y, row| {
            let down = f64::from(area.top + y);
            for (x, pixel) in (area.left..).zip(row) {
                let (x, y) = (f64::from(x) - center.0, down - center.1);
                let along = (x + center.0 + 0.5 - middle.0) * direction.0
                    + (y + center.1 + 0.5 - middle.1) * direction.1
                    - corner;
                let location = match self.style {
                    Style::Linear => along / length + 0.5,
                    Style::Radial => x.hypot(y) / radius,
                    Style::Angle => 1.0 - ((-y).atan2(x) - angle).rem_euclid(TAU) / TAU,
                    Style::Reflected => along.abs() / (length / 2.0),
                    Style::Diamond => {
                        let (one, other) = (
                            x * direction.0 + y * direction.1,
                            y * direction.0 - x * direction.1,
                        );
                        (one.abs() + other.abs()) / radius
                    }
                }
                .clamp(0.0, 1.0);
                *pixel = table[table_index(if self.is_reversed {
                    1.0 - location
                } else {
                    location
                })];
            }
        });
        image
    }
}
