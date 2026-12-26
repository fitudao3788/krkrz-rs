//! 成分ごとに縮められた画素を展開し、色に直す。

use std::io::{self, Read};

use flate2::read::ZlibDecoder;

use super::{ColorMode, reader::Reader};
use crate::load::invalid;

/// 1 つの成分。どの深さも 8 ビットに直してある。
pub type Plane = Vec<u8>;

#[derive(Clone, Copy)]
pub struct Shape {
    pub width: usize,
    pub height: usize,
    pub depth: u16,
    /// 行の長さを 4 バイトで表す、大きな形式 (PSB)。
    pub is_large: bool,
}

impl Shape {
    fn line(self) -> usize {
        (self.width * usize::from(self.depth)).div_ceil(8)
    }

    /// 同じ縮め方で続く、`count` 個の成分を読む。
    pub fn read(self, reader: &mut Reader, count: usize) -> io::Result<Vec<Plane>> {
        if !matches!(self.depth, 1 | 8 | 16 | 32) {
            return Err(invalid(format!(
                "{} ビットの成分には対応していません",
                self.depth
            )));
        }
        let (line, lines) = (self.line(), self.height * count);
        let size = line
            .checked_mul(lines)
            .filter(|&size| size <= 1 << 31)
            .ok_or_else(|| invalid("大きすぎます"))?;
        let method = reader.short()?;
        let mut bytes = match method {
            0 => reader.take(size)?.to_vec(),
            1 => {
                let lengths = (0..lines).map(|_| {
                    if self.is_large {
                        reader.length(false)
                    } else {
                        reader.short().map(usize::from)
                    }
                });
                let lengths: Vec<usize> = lengths.collect::<io::Result<_>>()?;
                let mut bytes = Vec::with_capacity(size);
                for length in lengths {
                    unpack(reader.take(length)?, line, &mut bytes);
                }
                bytes
            }
            2 | 3 => {
                let mut bytes = Vec::new();
                ZlibDecoder::new(reader.rest())
                    .take(size as u64)
                    .read_to_end(&mut bytes)?;
                bytes
            }
            _ => return Err(invalid(format!("縮め方 {method} が不明です"))),
        };
        bytes.resize(size, 0);
        if method == 3 && line > 0 {
            bytes
                .chunks_exact_mut(line)
                .for_each(|line| self.accumulate(line));
        }
        if line == 0 || self.height == 0 {
            return Ok(vec![Plane::new(); count]);
        }
        let planes = bytes.chunks_exact(line * self.height);
        Ok(planes.map(|plane| self.narrow(plane, line)).collect())
    }

    /// 左隣との差で表した行を、元の値に戻す。
    fn accumulate(self, line: &mut [u8]) {
        match self.depth {
            16 => {
                let mut previous = 0u16;
                for value in line.as_chunks_mut().0 {
                    previous = previous.wrapping_add(u16::from_be_bytes(*value));
                    *value = previous.to_be_bytes();
                }
            }
            32 => {
                // 上位のバイトから順に、バイトごとにまとめてある。
                accumulate_bytes(line);
                let split = line.to_vec();
                for (index, value) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    for (place, byte) in value.iter_mut().enumerate() {
                        *byte = split[place * self.width + index];
                    }
                }
            }
            _ => accumulate_bytes(line),
        }
    }

    fn narrow(self, plane: &[u8], line: usize) -> Plane {
        match self.depth {
            1 => plane
                .chunks_exact(line)
                .flat_map(|line| {
                    (0..self.width).map(|x| {
                        if line[x / 8] << (x % 8) & 0x80 == 0 {
                            255
                        } else {
                            0
                        }
                    })
                })
                .collect(),
            16 => plane.as_chunks::<2>().0.iter().map(|value| value[0]).collect(),
            32 => {
                let value = |&value: &[u8; 4]| {
                    // 32 ビットの値は、明るさに比例している。
                    let linear = f32::from_be_bytes(value).clamp(0.0, 1.0);
                    (linear.powf(1.0 / 2.2) * 255.0).round() as u8
                };
                plane.as_chunks().0.iter().map(value).collect()
            }
            _ => plane.to_vec(),
        }
    }
}

fn accumulate_bytes(line: &mut [u8]) {
    let mut previous = 0u8;
    for value in line {
        previous = previous.wrapping_add(*value);
        *value = previous;
    }
}

/// 1 行分の PackBits を展開する。長さが違っても、行の大きさにそろえる。
fn unpack(mut packed: &[u8], line: usize, out: &mut Vec<u8>) {
    let end = out.len() + line;
    while let [kind, rest @ ..] = packed
        && out.len() < end
    {
        let count = i32::from(*kind as i8);
        packed = match (count, rest) {
            (-128, _) => rest,
            (0.., _) => {
                let (literal, rest) = rest.split_at(rest.len().min(count as usize + 1));
                out.extend(literal);
                rest
            }
            (_, [value, rest @ ..]) => {
                out.resize(out.len() + (1 - count) as usize, *value);
                rest
            }
            (_, []) => rest,
        };
    }
    out.resize(end, 0);
}

/// 色の成分を、`0xAARRGGBB` の画素に直す。不透明度は `alpha` から取る。
pub fn to_pixels(
    mode: ColorMode,
    palette: &[u8],
    colors: &[&[u8]],
    alpha: Option<&[u8]>,
    count: usize,
) -> Vec<u32> {
    let color = |index: usize| -> [u8; 3] {
        let channel = |number: usize| {
            let plane = colors.get(number);
            plane.and_then(|plane| plane.get(index)).copied().unwrap_or(0)
        };
        match mode {
            ColorMode::Rgb => [channel(0), channel(1), channel(2)],
            // 値が大きいほど、インクが少ない。
            ColorMode::Cmyk => {
                let black = u32::from(channel(3));
                [0, 1, 2].map(|number| ((u32::from(channel(number)) * black + 127) / 255) as u8)
            }
            ColorMode::Indexed => {
                let index = usize::from(channel(0));
                [0, 256, 512].map(|start| palette.get(start + index).copied().unwrap_or(0))
            }
            ColorMode::Lab => lab(channel(0), channel(1), channel(2)),
            _ => [channel(0); 3],
        }
    };
    (0..count)
        .map(|index| {
            let [red, green, blue] = color(index);
            let alpha = alpha.map_or(255, |alpha| alpha.get(index).copied().unwrap_or(0));
            u32::from_be_bytes([alpha, red, green, blue])
        })
        .collect()
}

/// L*a*b* (D50) を sRGB に直す。
fn lab(lightness: u8, a: u8, b: u8) -> [u8; 3] {
    let y = (f32::from(lightness) * 100.0 / 255.0 + 16.0) / 116.0;
    let (x, z) = (
        y + (f32::from(a) - 128.0) / 500.0,
        y - (f32::from(b) - 128.0) / 200.0,
    );
    let restore = |value: f32| {
        if value > 6.0 / 29.0 {
            value.powi(3)
        } else {
            (value - 4.0 / 29.0) * 108.0 / 841.0
        }
    };
    let (x, y, z) = (restore(x) * 0.9642, restore(y), restore(z) * 0.8249);
    let encode = |value: f32| {
        let value = value.clamp(0.0, 1.0);
        let value = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (value * 255.0).round() as u8
    };
    [
        encode(3.1339 * x - 1.6169 * y - 0.4906 * z),
        encode(-0.9788 * x + 1.9161 * y + 0.0335 * z),
        encode(0.0719 * x - 0.2290 * y + 1.4052 * z),
    ]
}
