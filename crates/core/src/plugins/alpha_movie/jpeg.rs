//! 動画の 1 フレームの復号。標準のハフマン表を使う JPEG から、見出しと区切りの印を除いたもの。

use std::f32::consts::PI;

pub type Quantization = [u8; 64];

/// ジグザグに並んだ係数の、本来の位置。
const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7,
    14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39,
    46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// JPEG の規格書 (ITU-T T.81) の付録 K にある、符号の長さごとの個数。
const DC_COUNTS: [[u8; 16]; 2] = [
    [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0],
    [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0],
];
const AC_COUNTS: [[u8; 16]; 2] = [
    [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d],
    [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77],
];
/// よく使う順の値。続きは `remaining` で求める。
const AC_VALUES: [&[u8]; 2] = [
    &[
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22,
        0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33,
        0x62, 0x72, 0x82,
    ],
    &[
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13,
        0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0, 0x15, 0x62,
        0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1,
    ],
];

/// 表に残りの値を足す。残りは小さい順に並ぶ。
fn all_values(first: &[u8]) -> Vec<u8> {
    let sizes = |run: u8| (1..=10u8).map(move |size| run << 4 | size);
    let rest = (0..16).flat_map(sizes).filter(|value| !first.contains(value));
    first.iter().copied().chain(rest).collect()
}

/// 16 ビット先読みして、符号の長さと値を引く表。
struct Codes(Vec<(u8, u8)>);

impl Codes {
    fn new(counts: &[u8; 16], values: &[u8]) -> Self {
        let mut table = Vec::with_capacity(1 << 16);
        let mut values = values.iter();
        for (index, count) in counts.iter().enumerate() {
            for value in values.by_ref().take(usize::from(*count)) {
                table.resize(table.len() + (1 << (15 - index)), (index as u8 + 1, *value));
            }
        }
        table.resize(1 << 16, (16, 0));
        Self(table)
    }
}

pub struct Tables {
    /// 明るさ、色の順。
    dc: [Codes; 2],
    ac: [Codes; 2],
    cosines: [[f32; 8]; 8],
}

impl Default for Tables {
    fn default() -> Self {
        let simple: Vec<u8> = (0..12).collect();
        let cosine = |position: usize, wave: usize| {
            let scale = if wave == 0 { 0.5f32.sqrt() } else { 1.0 };
            ((2 * position + 1) as f32 * wave as f32 * PI / 16.0).cos() * scale / 2.0
        };
        Self {
            dc: DC_COUNTS.each_ref().map(|counts| Codes::new(counts, &simple)),
            ac: [0, 1].map(|kind| Codes::new(&AC_COUNTS[kind], &all_values(AC_VALUES[kind]))),
            cosines: std::array::from_fn(|position| std::array::from_fn(|wave| cosine(position, wave))),
        }
    }
}

struct Bits<'a> {
    bytes: &'a [u8],
    held: u64,
    count: u32,
}

impl Bits<'_> {
    /// 先の 16 ビット。足りない分は 0 とする。
    fn peek(&mut self) -> usize {
        while self.count < 32 {
            let byte = self.bytes.split_off_first().copied().unwrap_or(0);
            self.held = self.held << 8 | u64::from(byte);
            self.count += 8;
        }
        (self.held >> (self.count - 16)) as usize & 0xffff
    }

    fn code(&mut self, codes: &Codes) -> u8 {
        let (length, value) = codes.0[self.peek()];
        self.count -= u32::from(length);
        value
    }

    fn number(&mut self, length: u8) -> i32 {
        if length == 0 {
            return 0;
        }
        let value = (self.peek() >> (16 - length)) as i32;
        self.count -= u32::from(length);
        if value < 1 << (length - 1) {
            value - (1 << length) + 1
        } else {
            value
        }
    }
}

/// 1 つの成分。
pub struct Plane {
    pub width: usize,
    pub pixels: Vec<u8>,
}

pub struct Component<'a> {
    pub quantization: &'a Quantization,
    /// 色の成分は縦横が半分になる。
    pub is_color: bool,
}

/// `width` と `height` は 16 の倍数。
pub fn decode(
    tables: &Tables,
    bytes: &[u8],
    width: usize,
    height: usize,
    components: &[Component],
) -> Vec<Plane> {
    let mut bits = Bits {
        bytes,
        held: 0,
        count: 0,
    };
    let mut planes: Vec<Plane> = components
        .iter()
        .map(|component| {
            let shift = usize::from(component.is_color);
            Plane {
                width: width >> shift,
                pixels: vec![0; (width >> shift) * (height >> shift)],
            }
        })
        .collect();
    let mut last = [0; 2];
    for row in 0..height / 16 {
        for column in 0..width / 16 {
            for (component, plane) in components.iter().zip(&mut planes) {
                let blocks = if component.is_color { 1 } else { 2 };
                for index in 0..blocks * blocks {
                    let block = read_block(tables, &mut bits, component, &mut last);
                    let (x, y) = (
                        (column * blocks + index % blocks) * 8,
                        (row * blocks + index / blocks) * 8,
                    );
                    for (line, values) in block.as_chunks::<8>().0.iter().enumerate() {
                        let start = (y + line) * plane.width + x;
                        plane.pixels[start..start + 8].copy_from_slice(values);
                    }
                }
            }
        }
    }
    planes
}

fn read_block(tables: &Tables, bits: &mut Bits, component: &Component, last: &mut [i32; 2]) -> [u8; 64] {
    let kind = usize::from(component.is_color);
    let mut waves = [0.0f32; 64];
    let length = bits.code(&tables.dc[kind]);
    last[kind] += bits.number(length);
    waves[0] = (last[kind] * i32::from(component.quantization[0])) as f32;
    let mut index = 1;
    let mut is_flat = true;
    while index < 64 {
        let code = bits.code(&tables.ac[kind]);
        let (run, length) = (usize::from(code >> 4), code & 15);
        if length == 0 {
            if run == 15 {
                index += 16;
                continue;
            }
            break;
        }
        index += run;
        let Some(place) = ZIGZAG.get(index).map(|place| usize::from(*place)) else {
            break;
        };
        waves[place] = (bits.number(length) * i32::from(component.quantization[place])) as f32;
        is_flat = false;
        index += 1;
    }
    let level = |value: f32| (value + 128.5).clamp(0.0, 255.0) as u8;
    if is_flat {
        return [level(waves[0] / 8.0); 64];
    }
    let mut lines = [0.0f32; 64];
    for (line, waves) in lines
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .zip(waves.as_chunks::<8>().0)
    {
        if waves.iter().any(|wave| *wave != 0.0) {
            *line = std::array::from_fn(|x| (0..8).map(|wave| waves[wave] * tables.cosines[x][wave]).sum());
        }
    }
    let mut block = [0; 64];
    for (y, block) in block.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        *block = std::array::from_fn(|x| {
            level(
                (0..8)
                    .map(|wave| lines[wave * 8 + x] * tables.cosines[y][wave])
                    .sum(),
            )
        });
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_flat_frame() {
        // 色の 2 つは変化なし。明るさは最初の値が 5 で、残りは同じ。
        let text = "0000 0000 100101 1010 001010 001010 001010";
        let digits: Vec<u8> = text
            .bytes()
            .filter(|byte| *byte != b' ')
            .map(|byte| byte - b'0')
            .collect();
        let bytes: Vec<u8> = digits
            .chunks(8)
            .map(|bits| {
                bits.iter()
                    .enumerate()
                    .map(|(index, bit)| bit << (7 - index))
                    .sum()
            })
            .collect();
        let quantization = [16; 64];
        let component = |is_color| Component {
            quantization: &quantization,
            is_color,
        };
        let planes = decode(
            &Tables::default(),
            &bytes,
            16,
            16,
            &[component(true), component(true), component(false)],
        );
        assert_eq!(planes[0].pixels, [128; 64]);
        assert_eq!(planes[2].pixels, [138; 256]);
    }

    #[test]
    fn has_every_value_once() {
        for values in AC_VALUES {
            let mut values = all_values(values);
            assert_eq!(values.len(), 162);
            values.sort_unstable();
            values.dedup();
            assert_eq!(values.len(), 162);
        }
    }
}
