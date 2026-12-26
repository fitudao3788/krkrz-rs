//! 画像ファイルの読み込み。形式は中身で見分ける。

use std::{collections::HashMap, io};

use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

use crate::{Bitmap, Mask, Rect, bmp, jpeg_xr, tlg};

/// 読み込んだ画像の使い道。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelMode {
    /// 明るさだけを使う。
    Gray,
    /// パレットの番号を領域の番号として使う。
    Index,
}

pub struct Picture {
    pub bitmap: Bitmap,
    pub has_alpha: bool,
    pub tags: HashMap<String, String>,
}

pub(crate) fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("画像を読み込めません: {error}"),
    )
}

fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG")
}

fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\xff\xd8")
}

pub fn is_supported(bytes: &[u8]) -> bool {
    is_png(bytes) || is_jpeg(bytes) || bmp::is_bmp(bytes) || tlg::is_tlg(bytes) || jpeg_xr::is_jpeg_xr(bytes)
}

/// 展開せずに分かること。
pub struct Information {
    pub width: i32,
    pub height: i32,
    /// 1 画素のビット数。JPEG では分からない。
    pub bits: Option<u32>,
    /// パレットの色の数。BMP だけで分かる。
    pub colors: Option<usize>,
    /// PNG に書かれた位置と解像度。
    pub notes: Vec<(&'static str, String)>,
}

pub fn information(bytes: &[u8]) -> io::Result<Information> {
    let plain = |width, height, bits| Information {
        width,
        height,
        bits,
        colors: None,
        notes: Vec::new(),
    };
    if tlg::is_tlg(bytes) {
        let (width, height, colors) = tlg::header(bytes)?;
        return Ok(plain(width, height, Some(u32::from(colors) * 8)));
    }
    if is_png(bytes) {
        let reader = png::Decoder::new(io::Cursor::new(bytes))
            .read_info()
            .map_err(invalid)?;
        let info = reader.info();
        let bits = info.color_type.samples() as u32 * info.bit_depth as u32;
        let mut notes = Vec::new();
        if let Some(size) = info.pixel_dims {
            let unit = if size.unit == png::Unit::Meter {
                "meter"
            } else {
                "unknown"
            };
            notes.extend([
                ("reso_x", size.xppu.to_string()),
                ("reso_y", size.yppu.to_string()),
                ("reso_unit", unit.into()),
            ]);
        }
        return Ok(Information {
            notes,
            ..plain(info.width as i32, info.height as i32, Some(bits))
        });
    }
    if is_jpeg(bytes) {
        let mut decoder = zune_jpeg::JpegDecoder::new(ZCursor::new(bytes));
        decoder.decode_headers().map_err(invalid)?;
        let (width, height) = decoder
            .dimensions()
            .ok_or_else(|| invalid("大きさが分かりません"))?;
        return Ok(plain(width as i32, height as i32, None));
    }
    if jpeg_xr::is_jpeg_xr(bytes) {
        let (width, height) = jpeg_xr::size(bytes)?;
        return Ok(plain(width, height, None));
    }
    if bmp::is_bmp(bytes) {
        let bmp::Information {
            width,
            height,
            bits,
            colors,
        } = bmp::information(bytes)?;
        return Ok(Information {
            colors: Some(colors),
            ..plain(width, height, Some(bits as u32))
        });
    }
    Err(invalid("対応していない形式です"))
}

/// 展開せずに分かる幅と高さ。
pub fn size(bytes: &[u8]) -> io::Result<(i32, i32)> {
    information(bytes).map(|information| (information.width, information.height))
}

/// 展開する前に、大きさと注記が決まる画像。
pub struct Outline {
    pub bounds: Rect,
    pub tags: HashMap<String, String>,
}

/// 展開しないと決まらない形式なら `None`。
pub fn outline(bytes: &[u8]) -> Option<Outline> {
    let tags = if tlg::is_tlg(bytes) {
        tlg::tags(bytes).ok()?
    } else if is_jpeg(bytes) {
        HashMap::new()
    } else {
        return None;
    };
    let (width, height) = size(bytes).ok()?;
    (width > 0 && height > 0).then(|| Outline {
        bounds: Rect::new(0, 0, width, height),
        tags,
    })
}

pub fn load(bytes: &[u8]) -> io::Result<Picture> {
    if tlg::is_tlg(bytes) {
        let tlg::Tlg {
            bitmap,
            has_alpha,
            tags,
        } = tlg::decode(bytes)?;
        return Ok(Picture {
            bitmap,
            has_alpha,
            tags,
        });
    }
    if is_png(bytes) {
        return load_png(bytes);
    }
    if is_jpeg(bytes) {
        let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
        let decoded = decoder.decode().map_err(invalid)?;
        let (width, height) = decoder
            .dimensions()
            .ok_or_else(|| invalid("大きさが分かりません"))?;
        let pixels = decoded
            .as_chunks()
            .0
            .iter()
            .map(|&color| u32::from_le_bytes(color) | 0xff00_0000)
            .collect();
        let bitmap = Bitmap::from_pixels(width as i32, height as i32, pixels);
        return Ok(Picture {
            bitmap,
            has_alpha: false,
            tags: HashMap::new(),
        });
    }
    if bmp::is_bmp(bytes) || jpeg_xr::is_jpeg_xr(bytes) {
        let (bitmap, has_alpha) = if bmp::is_bmp(bytes) {
            bmp::decode(bytes)?
        } else {
            jpeg_xr::decode(bytes)?
        };
        return Ok(Picture {
            bitmap,
            has_alpha,
            tags: HashMap::new(),
        });
    }
    Err(invalid("対応していない形式です"))
}

fn load_png(bytes: &[u8]) -> io::Result<Picture> {
    let mut decoder = png::Decoder::new(io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::ALPHA | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(invalid)?;
    let mut tags = HashMap::new();
    let info = reader.info();
    let has_alpha = info.color_type.samples() % 2 == 0 && info.color_type != png::ColorType::Indexed
        || info.trns.is_some();
    let mut buffer = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or_else(|| invalid("大きすぎます"))?
    ];
    let frame = reader.next_frame(&mut buffer).map_err(invalid)?;
    let _ = reader.finish();
    for text in &reader.info().uncompressed_latin1_text {
        tags.insert(text.keyword.clone(), text.text.clone());
    }
    tags.extend(
        information(bytes)?
            .notes
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value)),
    );
    let buffer = &buffer[..frame.buffer_size()];
    let pixels = match frame.color_type {
        png::ColorType::Rgba => buffer
            .as_chunks()
            .0
            .iter()
            .map(|&[red, green, blue, alpha]| u32::from_le_bytes([blue, green, red, alpha]))
            .collect(),
        png::ColorType::GrayscaleAlpha => buffer
            .as_chunks()
            .0
            .iter()
            .map(|&[gray, alpha]| u32::from_le_bytes([gray, gray, gray, alpha]))
            .collect(),
        color => return Err(invalid(format!("{color:?} には対応していません"))),
    };
    Ok(Picture {
        bitmap: Bitmap::from_pixels(frame.width as i32, frame.height as i32, pixels),
        has_alpha,
        tags,
    })
}

/// 1 画素 1 バイトの画像として読む。
pub fn load_mask(bytes: &[u8], mode: PixelMode) -> io::Result<Mask> {
    if is_png(bytes) {
        let mut decoder = png::Decoder::new(io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::IDENTITY);
        let mut reader = decoder.read_info().map_err(invalid)?;
        let (color, depth) = (reader.info().color_type, reader.info().bit_depth as usize);
        let is_direct = match color {
            png::ColorType::Indexed => mode == PixelMode::Index,
            png::ColorType::Grayscale => true,
            _ => false,
        };
        if is_direct && depth <= 8 {
            let mut buffer = vec![
                0;
                reader
                    .output_buffer_size()
                    .ok_or_else(|| invalid("大きすぎます"))?
            ];
            let frame = reader.next_frame(&mut buffer).map_err(invalid)?;
            let highest = (1u32 << depth) - 1;
            let value = |sample: u32| {
                if color == png::ColorType::Grayscale {
                    (sample * 255 / highest) as u8
                } else {
                    sample as u8
                }
            };
            let mut pixels = Vec::with_capacity((frame.width * frame.height) as usize);
            for line in buffer.chunks(frame.line_size).take(frame.height as usize) {
                pixels.extend((0..frame.width as usize).map(|x| {
                    let bit = x * depth;
                    value(u32::from(line[bit / 8]) >> (8 - depth - bit % 8) & highest)
                }));
            }
            return Ok(Mask::from_pixels(frame.width as i32, frame.height as i32, pixels));
        }
    }
    if mode == PixelMode::Index
        && bmp::is_bmp(bytes)
        && let Some(indexes) = bmp::decode_indexes(bytes)?
    {
        return Ok(indexes);
    }
    let bitmap = load(bytes)?.bitmap;
    let pixels = bitmap
        .pixels()
        .iter()
        .map(|pixel| {
            let [blue, green, red, _] = pixel.to_le_bytes().map(u32::from);
            ((blue * 19 + green * 183 + red * 54) >> 8) as u8
        })
        .collect();
    Ok(Mask::from_pixels(bitmap.width(), bitmap.height(), pixels))
}

/// 可逆の PNG にする。
pub fn encode_png(bitmap: &Bitmap, with_alpha: bool) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut encoder = png::Encoder::new(&mut output, bitmap.width() as u32, bitmap.height() as u32);
    encoder.set_color(if with_alpha {
        png::ColorType::Rgba
    } else {
        png::ColorType::Rgb
    });
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(invalid)?;
    let count = if with_alpha { 4 } else { 3 };
    let bytes: Vec<u8> = bitmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let [blue, green, red, alpha] = pixel.to_le_bytes();
            [red, green, blue, alpha].into_iter().take(count)
        })
        .collect();
    writer.write_image_data(&bytes).map_err(invalid)?;
    writer.finish().map_err(invalid)?;
    Ok(output)
}

pub struct JpegOptions {
    /// 1 から 100 まで。
    pub quality: u8,
    /// 色の細かさ。0 は 4:2:0、1 は 4:2:2、2 は 4:4:4。
    pub subsampling: u8,
    pub is_progressive: bool,
}

impl Default for JpegOptions {
    fn default() -> Self {
        Self {
            quality: 90,
            subsampling: 0,
            is_progressive: true,
        }
    }
}

pub fn encode_jpeg(bitmap: &Bitmap, options: &JpegOptions) -> io::Result<Vec<u8>> {
    let too_large = |_| io::Error::new(io::ErrorKind::InvalidInput, "JPEG にするには画像が大きすぎます");
    let width = bitmap.width().try_into().map_err(too_large)?;
    let height = bitmap.height().try_into().map_err(too_large)?;
    let bytes: Vec<u8> = bitmap
        .pixels()
        .iter()
        .flat_map(|pixel| pixel.to_le_bytes())
        .collect();
    let mut output = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut output, options.quality);
    encoder.set_progressive(options.is_progressive);
    encoder.set_sampling_factor(match options.subsampling {
        0 => jpeg_encoder::SamplingFactor::F_2_2,
        1 => jpeg_encoder::SamplingFactor::F_2_1,
        _ => jpeg_encoder::SamplingFactor::F_1_1,
    });
    encoder
        .encode(&bytes, width, height, jpeg_encoder::ColorType::Bgra)
        .map_err(|error| io::Error::other(error.to_string()))?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tlg_encode::{Version, encode};

    #[test]
    fn outline_matches_decoded_picture() {
        let image = Bitmap::new(17, 9, 0x8012_3456);
        let tags = vec![("offs_x".to_owned(), "5".to_owned())];
        for version in [Version::Tlg5, Version::Tlg6] {
            let bytes = encode(&image, version, true, &tags).unwrap();
            let (outline, picture) = (outline(&bytes).unwrap(), load(&bytes).unwrap());
            assert_eq!(outline.bounds, picture.bitmap.bounds());
            assert_eq!(outline.tags, picture.tags);
            assert_eq!(outline.tags["offs_x"], "5");
        }
        assert!(outline(&encode_png(&image, true).unwrap()).is_none());
    }
}
