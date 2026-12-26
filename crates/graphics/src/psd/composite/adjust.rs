//! 色調補正レイヤー。

use std::io;

use super::{
    blend::{Color, largest, smallest, unpack, with_luminosity},
    color::{from_lab, read_color},
    gradient::{Gradient, Stop, from_linear, table_index, to_linear},
};
use crate::{
    Bitmap,
    psd::{Descriptor, Layer, Reader},
};

type Table = [u8; 256];

/// 決まった範囲の色相にだけ効く調整。
#[derive(Clone, Copy, Debug)]
struct HueRange {
    /// 効き始め、全体に効く範囲、効かなくなるところ。
    bounds: [f64; 4],
    hue: f64,
    saturation: f64,
    lightness: f64,
}

#[derive(Clone, Debug)]
pub enum Adjustment {
    /// 赤、緑、青を、別々に置き換える。
    Tables(Box<[Table; 3]>),
    Threshold(f32),
    Hue(HueChange),
    Vibrance {
        vibrance: f32,
        saturation: f32,
    },
    /// 色の系統ごとの、シアン、マゼンタ、イエロー、黒の増減。
    Selective {
        changes: [[f32; 4]; 9],
        is_relative: bool,
    },
    Mixer {
        rows: [[f32; 4]; 3],
        is_monochrome: bool,
    },
    Filter(PhotoFilter),
    /// 赤、黄、緑、シアン、青、マゼンタの重み。
    Monochrome {
        weights: [f32; 6],
        tint: Option<[u8; 3]>,
    },
    Map {
        colors: Vec<u32>,
        is_reversed: bool,
        is_dithered: bool,
    },
}

#[derive(Clone, Debug)]
pub struct HueChange {
    hue: f32,
    saturation: f64,
    lightness: f32,
    is_colorized: bool,
    /// 1 度ごとの、色相、彩度の倍率、明るさの増減。
    ranges: Option<Vec<[f32; 3]>>,
}

#[derive(Clone, Debug)]
pub struct PhotoFilter {
    matrix: [[f64; 3]; 3],
    keeps_luminosity: bool,
}

/// `points` を通る滑らかな曲線を、表にする。
pub fn curve(points: &[(f64, f64)]) -> Table {
    let mut points = points.to_vec();
    points.sort_by(|one, other| one.0.total_cmp(&other.0).then(one.1.total_cmp(&other.1)));
    points.dedup_by(|next, kept| (next.0 - kept.0).abs() < 1e-6);
    let count = points.len();
    if count < 2 {
        return std::array::from_fn(|index| index as u8);
    }
    // 両端が真っすぐになる、3 次のスプライン。
    let mut bends = vec![0.0; count];
    let mut steps = vec![(0.0, 0.0); count];
    for index in 1..count - 1 {
        let [before, own, after] = [points[index - 1], points[index], points[index + 1]];
        let (left, right) = (own.0 - before.0, after.0 - own.0);
        let change = (after.1 - own.1) / right - (own.1 - before.1) / left;
        let scale = (left + right) / 3.0 - left / 6.0 * steps[index - 1].0;
        steps[index] = (
            right / 6.0 / scale,
            (change - left / 6.0 * steps[index - 1].1) / scale,
        );
    }
    for index in (1..count - 1).rev() {
        bends[index] = steps[index].1 - steps[index].0 * bends[index + 1];
    }
    std::array::from_fn(|x| {
        let x = x as f64;
        let y = if x <= points[0].0 {
            points[0].1
        } else if x >= points[count - 1].0 {
            points[count - 1].1
        } else {
            let index = points[1..count - 1]
                .iter()
                .position(|point| x <= point.0)
                .unwrap_or(count - 2);
            let (from, to) = (points[index], points[index + 1]);
            let width = to.0 - from.0;
            let (before, after) = ((to.0 - x) / width, (x - from.0) / width);
            let bend = |part: f64, bend: f64| (part.powi(3) - part) * bend;
            before * from.1
                + after * to.1
                + (bend(before, bends[index]) + bend(after, bends[index + 1])) * width * width / 6.0
        };
        (y + 0.5) as u8
    })
}

/// 入力の黒と白、出力の黒と白、中間の明るさ。
fn levels([black, white, low, high, gamma]: [f64; 5]) -> Table {
    let (range, gamma) = ((white - black).max(1e-6), gamma.max(0.01));
    std::array::from_fn(|index| {
        let input = ((index as f64 - black) / range).clamp(0.0, 1.0);
        let input = (input * 255.0 + 0.5 + 1e-3).floor() / 255.0;
        let mut output = input.powf(1.0 / gamma);
        if gamma > 1.0 {
            // 暗いところでは、傾きに上限がある。
            let line = 0.93 * gamma.exp2() * input;
            output = if output <= 1e-6 || line <= 1e-6 {
                output.min(line)
            } else {
                (output.powi(-10) + line.powi(-10)).powf(-0.1)
            };
        }
        (low + output * (high - low) + 0.5) as u8
    })
}

/// 明るさとコントラストの、いまの方式の曲線。Photoshop の結果を測ったもの。
fn measured(brightness: f64, contrast: f64) -> Table {
    /// 5 刻みの明るさが 61 個、25 刻みのコントラストが 7 個。
    const CURVES: &[u8] = include_bytes!("brightness_contrast.bin");
    let (brightnesses, contrasts) = CURVES.split_at(61 * 256);
    let look_up = |curves: &[u8], place: f64, input: usize| {
        let last = curves.len() / 256 - 1;
        let place = place.clamp(0.0, last as f64);
        let index = (place as usize).min(last - 1);
        let [from, to] = [index, index + 1].map(|index| f64::from(curves[index * 256 + input]));
        (from + (to - from) * (place - index as f64) + 0.5) as u8
    };
    std::array::from_fn(|input| {
        let middle = look_up(brightnesses, (brightness + 150.0) / 5.0, input);
        look_up(contrasts, (contrast + 50.0) / 25.0, middle.into())
    })
}

fn legacy(brightness: f64, contrast: f64) -> Table {
    let contrast = contrast.clamp(-100.0, 99.0) / 100.0;
    let brightness = brightness / 255.0;
    std::array::from_fn(|index| {
        let value = index as f64 / 255.0 - 0.5;
        let value = if contrast >= 0.0 {
            (value + brightness) / (1.0 - contrast)
        } else {
            value * (1.0 + contrast) + brightness
        };
        ((value + 0.5) * 255.0 + 0.5) as u8
    })
}

fn exposure(exposure: f64, offset: f64, gamma: f64) -> Table {
    std::array::from_fn(|index| {
        let light = (index as f64 / 255.0).powf(2.2) * exposure.exp2() + offset;
        let light = light.max(0.0).powf(1.0 / gamma.max(0.01));
        (light.powf(1.0 / 2.2) * 255.0 + 0.5) as u8
    })
}

fn signed<const COUNT: usize>(reader: &mut Reader) -> io::Result<[f64; COUNT]> {
    let mut values = [0.0; COUNT];
    for value in &mut values {
        *value = (reader.short()? as i16).into();
    }
    Ok(values)
}

fn unsigned<const COUNT: usize>(reader: &mut Reader) -> io::Result<[f64; COUNT]> {
    let mut values = [0.0; COUNT];
    for value in &mut values {
        *value = reader.short()?.into();
    }
    Ok(values)
}

fn single(reader: &mut Reader) -> io::Result<f64> {
    Ok(f32::from_be_bytes(reader.array()?).into())
}

fn combine(tables: [Table; 3], shared: Table) -> Adjustment {
    Adjustment::Tables(Box::new(
        tables.map(|table| table.map(|value| shared[usize::from(value)])),
    ))
}

fn same(table: Table) -> Adjustment {
    Adjustment::Tables(Box::new([table; 3]))
}

impl Adjustment {
    /// 対応していないものは `None`。
    pub fn read(layer: &Layer) -> Option<Self> {
        layer.blocks.iter().find_map(|block| {
            let reader = &mut Reader::new(&block.content);
            let adjustment = match &block.key {
                b"nvrt" => Ok(Some(same(std::array::from_fn(|index| 255 - index as u8)))),
                b"levl" => read_levels(reader),
                b"curv" => read_curves(reader),
                b"hue " | b"hue2" => read_hue(reader),
                b"grdm" => read_map(reader),
                b"brit" => read_brightness(reader, layer.descriptor(b"CgEd", 4)),
                b"blnc" => read_balance(reader),
                b"selc" => read_selective(reader),
                b"mixr" => read_mixer(reader),
                b"phfl" => read_filter(reader),
                b"thrs" => reader.short().map(|level| Some(Self::Threshold(level.into()))),
                b"post" => reader.short().map(|count| {
                    let count = usize::from(count).clamp(2, 255);
                    let level = |index: usize| (index * count / 256).min(count - 1) * 255 / (count - 1);
                    Some(same(std::array::from_fn(|index| level(index) as u8)))
                }),
                b"expA" => (|| {
                    reader.short()?;
                    let [light, offset, gamma] = [single(reader)?, single(reader)?, single(reader)?];
                    Ok(Some(same(exposure(light, offset, gamma))))
                })(),
                b"vibA" => Ok(layer.descriptor(b"vibA", 4).map(|info| Self::Vibrance {
                    vibrance: (info.number("vibrance").unwrap_or(0.0) / 100.0) as f32,
                    saturation: (info.number("Strt").unwrap_or(0.0) / 100.0) as f32,
                })),
                b"blwh" => Ok(layer.descriptor(b"blwh", 4).map(|info| {
                    let weight = |name, default| (info.number(name).unwrap_or(default) / 100.0) as f32;
                    let tint = info
                        .child("tintColor")
                        .filter(|_| info.flag("useTint").unwrap_or(false));
                    Self::Monochrome {
                        weights: [
                            weight("Rd  ", 40.0),
                            weight("Yllw", 60.0),
                            weight("Grn ", 40.0),
                            weight("Cyn ", 60.0),
                            weight("Bl  ", 20.0),
                            weight("Mgnt", 80.0),
                        ],
                        tint: tint.map(|color| read_color(Some(color))),
                    }
                })),
                b"clrL" => Ok(None),
                _ => return None,
            };
            Some(adjustment.ok().flatten())
        })?
    }

    pub fn apply(&self, image: &mut Bitmap) {
        match self {
            Self::Tables(tables) => image.for_each_row(image.bounds(), |_, row| {
                for pixel in row.iter_mut().filter(|pixel| **pixel >> 24 != 0) {
                    let [alpha, red, green, blue] = pixel.to_be_bytes();
                    let at = |channel: usize, value: u8| tables[channel][usize::from(value)];
                    *pixel = u32::from_be_bytes([alpha, at(0, red), at(1, green), at(2, blue)]);
                }
            }),
            Self::Threshold(level) => recolor(image, |[red, green, blue], _| {
                let light = (0.2996 * red + 0.5906 * green + 0.1098 * blue) * 255.0;
                [if light >= level - 0.5 { 1.0 } else { 0.0 }; 3]
            }),
            Self::Hue(change) => recolor(image, |color, _| change.apply(color)),
            Self::Vibrance { vibrance, saturation } => {
                recolor(image, |color, _| vivid(color, *vibrance, *saturation));
            }
            Self::Selective { changes, is_relative } => {
                recolor(image, |color, _| select(color, changes, *is_relative));
            }
            Self::Mixer { rows, is_monochrome } => recolor(image, |color, _| {
                let mixed = rows.map(|row| {
                    let sum = row[0] * color[0] + row[1] * color[1] + row[2] * color[2] + row[3];
                    sum.clamp(0.0, 1.0)
                });
                if *is_monochrome { [mixed[0]; 3] } else { mixed }
            }),
            Self::Filter(filter) => recolor(image, |color, _| {
                let light = color.map(|value| to_linear(value.into()));
                let light = super::gradient::multiply(&filter.matrix, light);
                let filtered = light.map(|value| from_linear(value) as f32);
                if filter.keeps_luminosity {
                    with_luminosity(filtered, 0.3 * color[0] + 0.59 * color[1] + 0.11 * color[2])
                } else {
                    filtered
                }
            }),
            Self::Monochrome { weights, tint } => recolor(image, |color, _| {
                let value = monochrome(color, weights);
                match tint {
                    Some(tint) => tint.map(|tint| {
                        let tinted = (value * f32::from(tint) / 255.0 * 2.0).clamp(0.0, 1.0);
                        (tinted + value) / 2.0
                    }),
                    None => [value; 3],
                }
            }),
            Self::Map {
                colors,
                is_reversed,
                is_dithered,
            } => recolor(image, |[red, green, blue], (x, y)| {
                let light = 0.299 * red + 0.587 * green + 0.114 * blue;
                let light = if *is_reversed { 1.0 - light } else { light };
                let (color, _) = unpack(colors[table_index(light.into())]);
                let shift = if *is_dithered { dither(x, y) / 255.0 } else { 0.0 };
                color.map(|value| value + shift)
            }),
        }
    }
}

fn read_levels(reader: &mut Reader) -> io::Result<Option<Adjustment>> {
    if reader.short()? != 2 {
        return Ok(None);
    }
    let mut table = || -> io::Result<Table> {
        let [black, white, low, high, gamma] = unsigned(reader)?;
        Ok(levels([black, white, low, high, gamma / 100.0]))
    };
    let shared = table()?;
    let tables: io::Result<[Table; 3]> = (|| Ok([table()?, table()?, table()?]))();
    Ok(Some(combine(tables?, shared)))
}

fn read_curves(reader: &mut Reader) -> io::Result<Option<Adjustment>> {
    /// 1 つの曲線に置ける点の上限。
    const MOST: u16 = 64;
    fn read_table(reader: &mut Reader, is_drawn: bool) -> io::Result<Option<Table>> {
        if is_drawn {
            return reader.array().map(Some);
        }
        let count = reader.short()?;
        if count > MOST {
            return Ok(None);
        }
        let points = (0..count).map(|_| {
            let [output, input] = unsigned(reader)?;
            Ok((input, output))
        });
        Ok(Some(curve(&points.collect::<io::Result<Vec<_>>>()?)))
    }
    let is_drawn = reader.byte()? != 0;
    let (version, channels) = (reader.short()?, reader.long()?);
    let channels: Vec<u32> = match version {
        1 => (0..32).filter(|bit| channels >> bit & 1 != 0).collect(),
        4 => (0..channels.min(64)).collect(),
        _ => return Ok(None),
    };
    let mut curves = Vec::new();
    for channel in channels {
        let Some(table) = read_table(reader, is_drawn)? else {
            return Ok(None);
        };
        curves.push((channel, table));
    }
    // 後ろに続くものがあれば、そちらを使う。
    if version == 1 && reader.rest().starts_with(b"Crv ") {
        reader.take(6)?;
        let mut later = Vec::new();
        for _ in 0..reader.long()?.min(64) {
            let channel = reader.short()?.into();
            let Some(table) = read_table(reader, is_drawn)? else {
                return Ok(None);
            };
            later.push((channel, table));
        }
        curves = later;
    }
    let of = |channel: u32| {
        let curve = curves.iter().rfind(|(number, _)| *number == channel);
        curve.map_or_else(|| std::array::from_fn(|index| index as u8), |(_, table)| *table)
    };
    Ok(Some(combine([of(1), of(2), of(3)], of(0))))
}

fn read_brightness(reader: &mut Reader, info: Option<Descriptor>) -> io::Result<Option<Adjustment>> {
    let [brightness, contrast] = signed(reader)?;
    let Some(info) = info else {
        return Ok(Some(same(legacy(brightness, contrast))));
    };
    let brightness = info.number("Brgh").unwrap_or(brightness);
    let contrast = info.number("Cntr").unwrap_or(contrast);
    let make = if info.flag("useLegacy").unwrap_or(false) {
        legacy
    } else {
        measured
    };
    Ok(Some(same(make(brightness, contrast))))
}

fn read_balance(reader: &mut Reader) -> io::Result<Option<Adjustment>> {
    let [dark, middle, bright]: [[f64; 3]; 3] = [signed(reader)?, signed(reader)?, signed(reader)?];
    let keeps_luminosity = reader.byte()? != 0;
    let most = |values: [f64; 3]| values.into_iter().fold(f64::MIN, f64::max);
    let least = |values: [f64; 3]| values.into_iter().fold(f64::MAX, f64::min);
    let tables = std::array::from_fn(|channel| {
        let (dark_own, middle_own, bright_own) = (dark[channel], middle[channel], bright[channel]);
        let (black, white, gamma) = if keeps_luminosity {
            let center = (most(middle) + least(middle)) / 2.0;
            (
                most(dark) - dark_own,
                255.0 - (bright_own - least(bright)),
                (middle_own - center) / 100.0,
            )
        } else {
            let gamma = (dark_own + 2.0 * middle_own + bright_own) / 200.0;
            ((-dark_own).max(0.0), 255.0 - bright_own.max(0.0), gamma)
        };
        levels([black, white, 0.0, 255.0, gamma.exp2()])
    });
    Ok(Some(Adjustment::Tables(Box::new(tables))))
}

fn read_selective(reader: &mut Reader) -> io::Result<Option<Adjustment>> {
    reader.short()?;
    let is_relative = reader.short()? == 0;
    // 先頭は使われていない。
    signed::<4>(reader)?;
    let mut changes = [[0.0; 4]; 9];
    for change in &mut changes {
        *change = signed(reader)?.map(|value: f64| value as f32 / 100.0);
    }
    Ok(Some(Adjustment::Selective { changes, is_relative }))
}

fn read_mixer(reader: &mut Reader) -> io::Result<Option<Adjustment>> {
    reader.short()?;
    let is_monochrome = reader.short()? != 0;
    let mut rows = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
    if reader.rest().len() < 10 {
        return Ok(None);
    }
    for row in &mut rows {
        let Ok([red, green, blue, _, shift]) = signed(reader) else {
            break;
        };
        *row = [red, green, blue, shift].map(|value| value as f32 / 100.0);
    }
    Ok(Some(Adjustment::Mixer { rows, is_monochrome }))
}

fn read_filter(reader: &mut Reader) -> io::Result<Option<Adjustment>> {
    let color = match reader.short()? {
        3 => {
            let [lightness, a, b] = [reader.int()?, reader.int()?, reader.int()?];
            from_lab([lightness, a, b].map(|value| f64::from(value) / 100.0))
        }
        2 => {
            let space = reader.short()?;
            let values = [reader.short()?, reader.short()?, reader.short()?];
            reader.short()?;
            match space {
                0 => values.map(wide_to_byte),
                7 => {
                    let [a, b] = [values[1], values[2]].map(|value| f64::from(value as i16) / 100.0);
                    from_lab([f64::from(values[0]) / 100.0, a, b])
                }
                _ => return Ok(None),
            }
        }
        _ => return Ok(None),
    };
    let density = f64::from(reader.long()?) / 100.0;
    let keeps_luminosity = reader.byte()? != 0;
    Ok(Some(Adjustment::Filter(PhotoFilter::new(
        color,
        density,
        keeps_luminosity,
    ))))
}

fn wide_to_byte(value: u16) -> u8 {
    (f64::from(value) / 257.0 + 0.5) as u8
}

fn read_map(reader: &mut Reader) -> io::Result<Option<Adjustment>> {
    let version = reader.short()?;
    let (is_reversed, is_dithered) = (reader.byte()? != 0, reader.byte()? != 0);
    match version {
        1 => {}
        3 => {
            reader.take(4)?;
        }
        _ => return Ok(None),
    }
    reader.units()?;
    let mut stops = Vec::new();
    for _ in 0..reader.short()? {
        let (location, midpoint, space) = (reader.long()?, reader.long()?, reader.short()?);
        let color = [reader.short()?, reader.short()?, reader.short()?];
        reader.take(4)?;
        if space != 0 {
            return Ok(None);
        }
        stops.push(Stop {
            location: f64::from(location) / 4096.0,
            midpoint: f64::from(midpoint) / 100.0,
            values: color.map(|value| f64::from(wide_to_byte(value)) / 255.0),
        });
    }
    if stops.len() < 2 {
        return Ok(None);
    }
    for _ in 0..reader.short()? {
        reader.take(10)?;
    }
    reader.take(2)?;
    let smoothness = f64::from(reader.short()?) / 4096.0;
    Ok(Some(Adjustment::Map {
        colors: Gradient::classic(stops, smoothness).table(),
        is_reversed,
        is_dithered,
    }))
}

fn read_hue(reader: &mut Reader) -> io::Result<Option<Adjustment>> {
    if reader.short()? != 2 {
        return Ok(None);
    }
    let is_colorized = reader.byte()? != 0;
    reader.byte()?;
    let (colorization, whole): ([f64; 3], [f64; 3]) = (signed(reader)?, signed(reader)?);
    let mut ranges = Vec::new();
    for _ in 0..6 {
        let [start, full, falling, end, hue, saturation, lightness] = signed(reader)?;
        ranges.push(HueRange {
            bounds: [start, full, falling, end],
            hue,
            saturation,
            lightness,
        });
    }
    ranges.retain(|range| !is_colorized && [range.hue, range.saturation, range.lightness] != [0.0; 3]);
    let [hue, saturation, lightness] = if is_colorized { colorization } else { whole };
    Ok(Some(Adjustment::Hue(HueChange {
        hue: hue as f32,
        saturation: saturation / 100.0,
        lightness: (lightness / 100.0).clamp(-1.0, 1.0) as f32,
        is_colorized,
        ranges: (!ranges.is_empty()).then(|| hue_table(&ranges)),
    })))
}

/// 彩度に掛ける倍率。
fn saturation_scale(amount: f64) -> f64 {
    if amount > 0.0 {
        (1.0 / (1.0 - amount).max(1e-9)).min(128.0)
    } else {
        (1.0 + amount).max(0.0)
    }
}

fn hue_table(ranges: &[HueRange]) -> Vec<[f32; 3]> {
    let mut table = vec![[0.0; 3]; 361];
    for range in ranges {
        let from_start = |hue: f64| (hue - range.bounds[0]).rem_euclid(360.0);
        let full = from_start(range.bounds[1]);
        let falling = from_start(range.bounds[2]).max(full);
        let end = from_start(range.bounds[3]).max(falling);
        for (degree, sums) in table.iter_mut().enumerate() {
            let hue = from_start(degree as f64);
            let weight = if hue < full {
                hue / full
            } else if hue <= falling {
                1.0
            } else if hue <= end {
                (end - hue) / (end - falling)
            } else {
                0.0
            };
            sums[0] += (weight * range.hue) as f32;
            sums[1] += ((saturation_scale(range.saturation / 100.0) - 1.0) * weight) as f32;
            sums[2] += (weight * range.lightness / 100.0) as f32;
        }
    }
    table
}

/// 色相 (0 から 1)、彩度、明るさ。
fn to_hsl(color: Color) -> [f32; 3] {
    let [red, green, blue] = color;
    let (high, low) = (largest(color), smallest(color));
    let (light, range) = ((high + low) / 2.0, high - low);
    if range < 1e-7 {
        return [0.0, 0.0, light];
    }
    let saturation = range / if light > 0.5 { 2.0 - high - low } else { high + low };
    let hue = if high == red {
        (green - blue) / range + if green < blue { 6.0 } else { 0.0 }
    } else if high == green {
        (blue - red) / range + 2.0
    } else {
        (red - green) / range + 4.0
    };
    [hue / 6.0, saturation, light]
}

fn from_hsl([hue, saturation, light]: [f32; 3]) -> Color {
    if saturation <= 0.0 {
        return [light; 3];
    }
    let high = if light < 0.5 {
        light * (1.0 + saturation)
    } else {
        light + saturation - light * saturation
    };
    let low = 2.0 * light - high;
    [1.0 / 3.0, 0.0, -1.0 / 3.0].map(|shift| {
        let place = hue + shift;
        let place = place + if place < 0.0 { 1.0 } else { 0.0 } - if place > 1.0 { 1.0 } else { 0.0 };
        if place < 1.0 / 6.0 {
            low + (high - low) * 6.0 * place
        } else if place < 0.5 {
            high
        } else if place < 2.0 / 3.0 {
            low + (high - low) * (2.0 / 3.0 - place) * 6.0
        } else {
            low
        }
    })
}

/// 正なら白に、負なら黒に近づける。
fn lighten(value: f32, amount: f32) -> f32 {
    if amount > 0.0 {
        value + (1.0 - value) * amount
    } else {
        value * (1.0 + amount)
    }
}

impl HueChange {
    fn apply(&self, mut color: Color) -> Color {
        let [hue, _, light] = to_hsl(color);
        if self.is_colorized {
            let saturation = self.saturation.clamp(0.0, 1.0) as f32;
            return from_hsl([
                self.hue.rem_euclid(360.0) / 360.0,
                saturation,
                lighten(light, self.lightness),
            ]);
        }
        let change = self.ranges.as_ref().map_or([0.0; 3], |table| {
            let place = hue * 359.0;
            let index = (place as usize).min(359);
            let part = place - index as f32;
            std::array::from_fn(|item| table[index][item] * (1.0 - part) + table[index + 1][item] * part)
        });
        let lightness = change[2].clamp(-1.0, 1.0);
        let (high, low) = (largest(color), smallest(color));
        color = color.map(|value| {
            let target = if lightness > 0.0 {
                high - value
            } else {
                value - low
            };
            lighten(value + target * lightness, self.lightness)
        });
        let turn = self.hue + change[0];
        let scale = saturation_scale(self.saturation) * (1.0 + f64::from(change[1])).max(0.0);
        if turn == 0.0 && scale == 1.0 {
            return color;
        }
        let [hue, saturation, light] = to_hsl(color);
        let saturation = (f64::from(saturation) * scale).clamp(0.0, 1.0) as f32;
        from_hsl([(hue + turn / 360.0).rem_euclid(1.0), saturation, light])
    }
}

/// 鮮やかさを、もともと鮮やかなところほど控えめに変える。
fn vivid(mut color: Color, vibrance: f32, saturation: f32) -> Color {
    /// Photoshop の結果から求めた、彩度ごとの増え方。
    const GAINS: [(f32, f32); 9] = [
        (0.0, 0.0),
        (0.145, 0.062),
        (0.396, 0.131),
        (0.598, 0.162),
        (0.754, 0.139),
        (0.867, 0.092),
        (0.942, 0.046),
        (0.984, 0.013),
        (1.0, 0.0),
    ];
    let to_light = |color: Color| {
        color.map(|value| to_linear(f64::from((value.clamp(0.0, 1.0) * 255.0 + 0.5).floor()) / 255.0) as f32)
    };
    let to_color = |light: Color| light.map(|value| from_linear(value.into()) as f32);
    if vibrance != 0.0 {
        let light = to_light(color);
        let (high, low) = (largest(light), smallest(light));
        if high > low {
            let vividness = (high - low) / high;
            let gain = if vibrance < 0.0 {
                1.0 - 0.75 * vividness.powf(1.45)
            } else {
                let index = GAINS[1..8]
                    .iter()
                    .position(|(start, _)| vividness <= *start)
                    .unwrap_or(7);
                let (from, to) = (GAINS[index], GAINS[index + 1]);
                let along = ((vividness - from.0) / (to.0 - from.0)).clamp(0.0, 1.0);
                from.1 + (to.1 - from.1) * along
            };
            color = to_color(light.map(|value| high - (1.0 + vibrance * gain) * (high - value)));
        }
    }
    if saturation != 0.0 {
        let light = to_light(color);
        let gray = 0.2878 * light[0] + 0.7122 * light[1];
        color = to_color(light.map(|value| gray + (1.0 + saturation) * (value - gray)));
    }
    color
}

fn select(color: Color, changes: &[[f32; 4]; 9], is_relative: bool) -> Color {
    let (high, low) = (largest(color), smallest(color));
    let middle = color[0] + color[1] + color[2] - high - low;
    let top = |channel: usize| {
        if color[channel] >= high {
            high - middle
        } else {
            0.0
        }
    };
    let bottom = |channel: usize| if color[channel] <= low { middle - low } else { 0.0 };
    let gray = 1.0 - (high - 0.5).abs() - (low - 0.5).abs();
    let weights = [
        top(0),
        bottom(2),
        top(1),
        bottom(0),
        top(2),
        bottom(1),
        (low - 0.5).max(0.0) * 2.0,
        gray.clamp(0.0, 1.0),
        (0.5 - high).max(0.0) * 2.0,
    ];
    std::array::from_fn(|channel| {
        let value = color[channel];
        let mut result = value;
        for (weight, change) in weights
            .into_iter()
            .zip(changes)
            .filter(|(weight, _)| *weight > 0.0)
        {
            let (ink, black) = (change[channel], change[3]);
            let target = if is_relative {
                let inked = (value - ink * (1.0 - value)).clamp(0.0, 1.0);
                (inked - black * (1.0 - inked)).clamp(0.0, 1.0)
            } else {
                (value - ink - black * (1.0 + ink)).clamp(0.0, 1.0)
            };
            result += weight * (target - value);
        }
        result.clamp(0.0, 1.0)
    })
}

fn monochrome(color: Color, weights: &[f32; 6]) -> f32 {
    let [red, green, blue] = color;
    let (high, low) = (largest(color), smallest(color));
    let middle = red + green + blue - high - low;
    let primary = if red >= green && red >= blue {
        0
    } else if green >= blue {
        2
    } else {
        4
    };
    let secondary = if blue <= red && blue <= green {
        1
    } else if red <= green {
        3
    } else {
        5
    };
    (low + (middle - low) * weights[secondary] + (high - middle) * weights[primary]).clamp(0.0, 1.0)
}

/// 場所ごとに決まる、-0.5 から 0.5 の値。
fn dither(x: i32, y: i32) -> f32 {
    const ORDER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    (f32::from(ORDER[(y & 3) as usize][(x & 3) as usize]) + 0.5) / 16.0 - 0.5
}

impl PhotoFilter {
    fn new(color: [u8; 3], density: f64, keeps_luminosity: bool) -> Self {
        const TO_XYZ: [[f64; 3]; 3] = [
            [0.436_074_7, 0.385_064_9, 0.143_080_4],
            [0.222_504_5, 0.716_878_6, 0.060_616_9],
            [0.013_932_2, 0.097_104_5, 0.714_173_3],
        ];
        let density = density.clamp(0.0, 1.0);
        let light = color.map(|value| to_linear(f64::from(value) / 255.0));
        let scaled = TO_XYZ.map(|row| {
            let filtered = row[0] * light[0] + row[1] * light[1] + row[2] * light[2];
            let scale = 1.0 - density + density * filtered / row.iter().sum::<f64>();
            row.map(|value| value * scale)
        });
        let back = inverse(&TO_XYZ);
        Self {
            matrix: std::array::from_fn(|row| {
                std::array::from_fn(|column| (0..3).map(|item| back[row][item] * scaled[item][column]).sum())
            }),
            keeps_luminosity,
        }
    }
}

fn inverse(matrix: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let minor = |row: usize, column: usize| {
        let at = |down: usize, right: usize| matrix[(row + down) % 3][(column + right) % 3];
        at(1, 1) * at(2, 2) - at(1, 2) * at(2, 1)
    };
    let determinant: f64 = (0..3).map(|column| matrix[0][column] * minor(0, column)).sum();
    std::array::from_fn(|row| std::array::from_fn(|column| minor(column, row) / determinant))
}

/// 透明でない画素の色を変える。
fn recolor(image: &mut Bitmap, change: impl Fn(Color, (i32, i32)) -> Color + Sync + Send) {
    image.for_each_row(image.bounds(), |y, row| {
        for (x, pixel) in (0..).zip(row).filter(|(_, pixel)| **pixel >> 24 != 0) {
            let (color, alpha) = unpack(*pixel);
            *pixel = super::blend::pack(change(color, (x, y)), alpha);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(one: Color, other: Color) -> bool {
        one.iter()
            .zip(other)
            .all(|(one, other)| (one - other).abs() < 2e-3)
    }

    #[test]
    fn makes_tables() {
        let straight: Table = std::array::from_fn(|index| index as u8);
        assert_eq!(curve(&[(0.0, 0.0), (255.0, 255.0)]), straight);
        assert_eq!(levels([0.0, 255.0, 0.0, 255.0, 1.0]), straight);
        assert_eq!(measured(0.0, 0.0), straight);
        assert_eq!(legacy(0.0, 0.0), straight);
        assert_eq!(exposure(0.0, 0.0, 1.0), straight);
        let bent = curve(&[(0.0, 0.0), (128.0, 192.0), (255.0, 255.0)]);
        assert_eq!((bent[0], bent[128], bent[255]), (0, 192, 255));
        assert_eq!(levels([50.0, 100.0, 0.0, 200.0, 1.0])[75], 100);
    }

    #[test]
    fn converts_colors() {
        for color in [[0.2, 0.7, 0.4], [0.9, 0.1, 0.8], [0.5; 3]] {
            assert!(close(from_hsl(to_hsl(color)), color));
            let filter = PhotoFilter::new([236, 138, 0], 0.0, false);
            let light = color.map(|value| to_linear(value.into()));
            let same = crate::psd::composite::gradient::multiply(&filter.matrix, light);
            assert!(close(same.map(|value| from_linear(value) as f32), color));
            assert!(close(vivid(color, 0.0, -1.0), [vivid(color, 0.0, -1.0)[0]; 3]));
        }
        assert_eq!(monochrome([1.0, 0.0, 0.0], &[0.4, 0.6, 0.4, 0.6, 0.2, 0.8]), 0.4);
        assert_eq!(select([1.0, 0.0, 0.0], &[[0.0; 4]; 9], true), [1.0, 0.0, 0.0]);
    }
}
