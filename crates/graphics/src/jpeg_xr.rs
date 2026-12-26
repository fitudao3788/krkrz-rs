//! JPEG XR の画像。

use std::io;

use jxr::{ChannelLayout, DecodeRequest, DecodedSamples, JxrView, PixelFormat};

use crate::{Bitmap, load::invalid};

pub fn is_jpeg_xr(bytes: &[u8]) -> bool {
    bytes.starts_with(b"II\xbc")
}

fn parse(bytes: &[u8]) -> io::Result<JxrView<'_>> {
    JxrView::parse(bytes).map_err(invalid)
}

pub fn size(bytes: &[u8]) -> io::Result<(i32, i32)> {
    let (width, height) = parse(bytes)?.info().dimensions();
    Ok((width as i32, height as i32))
}

/// 画像と、不透明度を持つかどうか。
pub fn decode(bytes: &[u8]) -> io::Result<(Bitmap, bool)> {
    let view = parse(bytes)?;
    let info = view.info();
    let (width, height) = info.dimensions();
    let has_alpha = info.alpha.is_some();
    // 成分の並びは、画像に合うものだけが使える。
    let layouts = if has_alpha {
        [ChannelLayout::Bgra, ChannelLayout::Rgba, ChannelLayout::LumaAlpha]
    } else {
        [ChannelLayout::Bgr, ChannelLayout::Rgb, ChannelLayout::Luma]
    };
    let mut result = None;
    for layout in layouts {
        let request = DecodeRequest::new(PixelFormat::U8(layout));
        match view.decoder().decode(&request) {
            Ok(image) => {
                result = Some(Ok((layout, image)));
                break;
            }
            Err(error) => {
                result.get_or_insert(Err(error));
            }
        }
    }
    let (layout, image) = result.expect("並びは 1 つ以上ある").map_err(invalid)?;
    let DecodedSamples::U8(samples) = image.samples else {
        return Err(invalid("8 ビットの成分ではありません"));
    };
    let plane = image.planes.first().ok_or_else(|| invalid("画素がありません"))?;
    let channels = layout.channel_count() as usize;
    let mut pixels = Vec::with_capacity(width as usize * height as usize);
    for line in samples[plane.byte_offset..]
        .chunks(plane.row_stride_bytes)
        .take(height as usize)
    {
        pixels.extend(line.chunks_exact(channels).take(width as usize).map(|channels| {
            let color = match (layout, channels) {
                (ChannelLayout::Bgra, &[blue, green, red, alpha])
                | (ChannelLayout::Rgba, &[red, green, blue, alpha]) => [blue, green, red, alpha],
                (ChannelLayout::Rgb, &[red, green, blue]) | (_, &[blue, green, red]) => {
                    [blue, green, red, 0xff]
                }
                (_, &[gray, alpha]) => [gray, gray, gray, alpha],
                (_, &[gray, ..]) => [gray, gray, gray, 0xff],
                (_, &[]) => [0; 4],
            };
            u32::from_le_bytes(if info.premultiplied_alpha {
                divide(color)
            } else {
                color
            })
        }));
    }
    if pixels.len() != width as usize * height as usize {
        return Err(invalid("画素が足りません"));
    }
    Ok((
        Bitmap::from_pixels(width as i32, height as i32, pixels),
        has_alpha,
    ))
}

/// 不透明度を掛けてある色を、元の色に戻す。
fn divide([blue, green, red, alpha]: [u8; 4]) -> [u8; 4] {
    let restore = |channel: u8| {
        let value = u32::from(channel) * 255 + u32::from(alpha) / 2;
        value.checked_div(alpha.into()).unwrap_or(0).min(255) as u8
    };
    [restore(blue), restore(green), restore(red), alpha]
}

#[cfg(test)]
mod tests {
    use jxr::{EncodeRequest, SourceImage, SourceSamples};

    use super::*;

    const SIZE: (u32, u32) = (37, 21);

    fn round_trip(layout: ChannelLayout) -> (Vec<u8>, Bitmap, bool) {
        let count = (SIZE.0 * SIZE.1) as usize * layout.channel_count() as usize;
        let samples: Vec<u8> = (0..count).map(|index| (index * 7 + index / 111) as u8).collect();
        let source = SourceImage::new(
            SIZE.0,
            SIZE.1,
            PixelFormat::U8(layout),
            SourceSamples::U8(&samples),
        )
        .unwrap();
        let bytes = jxr::encode(&source, &EncodeRequest::lossless()).unwrap();
        assert!(is_jpeg_xr(&bytes));
        assert_eq!(size(&bytes).unwrap(), (SIZE.0 as i32, SIZE.1 as i32));
        let (bitmap, has_alpha) = decode(&bytes).unwrap();
        (samples, bitmap, has_alpha)
    }

    #[test]
    fn keeps_colors_and_alpha() {
        for layout in [ChannelLayout::Bgra, ChannelLayout::Rgba] {
            let (samples, bitmap, has_alpha) = round_trip(layout);
            assert!(has_alpha);
            for (pixel, &[first, green, third, alpha]) in bitmap.pixels().iter().zip(samples.as_chunks().0) {
                let (blue, red) = if layout == ChannelLayout::Bgra {
                    (first, third)
                } else {
                    (third, first)
                };
                assert_eq!(pixel.to_le_bytes(), [blue, green, red, alpha]);
            }
        }
    }

    #[test]
    fn opens_images_without_alpha() {
        let (samples, bitmap, has_alpha) = round_trip(ChannelLayout::Rgb);
        assert!(!has_alpha);
        for (pixel, &[red, green, blue]) in bitmap.pixels().iter().zip(samples.as_chunks().0) {
            assert_eq!(pixel.to_le_bytes(), [blue, green, red, 0xff]);
        }
        let (samples, bitmap, _) = round_trip(ChannelLayout::Luma);
        for (pixel, gray) in bitmap.pixels().iter().zip(samples) {
            assert_eq!(pixel.to_le_bytes(), [gray, gray, gray, 0xff]);
        }
    }

    #[test]
    fn rejects_broken_data() {
        assert!(decode(b"II\xbc\x01broken").is_err());
    }
}
