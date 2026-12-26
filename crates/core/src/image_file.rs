//! スクリプトが指定する形式での、画像の保存と、画像ファイルの情報。

use krkrz_graphics::{
    Bitmap, bmp,
    load::{self, JpegOptions, encode_jpeg, encode_png},
    tlg_encode::{self, Version},
};
use krkrz_tjs2::{Call, Error, Object, Result, Value};

use crate::{engine::engine, storage};

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Bmp,
    Png,
    Jpeg,
    Tlg,
}

impl Format {
    /// `png` や `jpg90` のような指定か、`.png` のような拡張子から決める。
    fn find(kind: &str) -> Option<Self> {
        Some(match kind {
            ".bmp" | ".dib" => Self::Bmp,
            ".png" => Self::Png,
            ".jpg" | ".jpeg" | ".jif" => Self::Jpeg,
            ".tlg" | ".tlg5" | ".tlg6" => Self::Tlg,
            kind if kind.starts_with("bmp") => Self::Bmp,
            kind if kind.starts_with("png") => Self::Png,
            kind if kind.starts_with("jpg") => Self::Jpeg,
            kind if kind.starts_with("tlg") => Self::Tlg,
            _ => return None,
        })
    }
}

fn jpeg_options(kind: &str, extra: &[(String, Value)]) -> Result<JpegOptions> {
    let mut options = JpegOptions::default();
    let digits: String = kind.chars().filter(char::is_ascii_digit).collect();
    if let Ok(quality) = digits.parse::<u32>() {
        options.quality = if quality == 0 { 10 } else { quality.min(100) as u8 };
    }
    for (name, value) in extra {
        match name.as_str() {
            "quality" => options.quality = value.int()?.clamp(1, 100) as u8,
            "subsampling" => options.subsampling = value.int()?.clamp(0, 2) as u8,
            "progressive" => options.is_progressive = value.truthy(),
            _ => {}
        }
    }
    Ok(options)
}

/// `名前, 種類, 付け加える情報の辞書` の引数で保存する。
pub fn save(image: &Bitmap, call: &Call) -> Result<Value> {
    let name = call.get::<String>(0)?;
    let kind = call.get_or::<String>(1, "bmp".into())?.to_lowercase();
    let plugins = engine().images.plugins.all();
    if let Some(bytes) = plugins.iter().find_map(|plugin| plugin.save(image, &kind)) {
        engine().storage.borrow_mut().write(&name, &bytes?)?;
        return Ok(Value::Void);
    }
    let format = Format::find(&kind)
        .ok_or_else(|| Error::message(format!("{kind} の形式では画像を保存できません")))?;
    let extra = call.arg(2).as_object().map(Object::members).unwrap_or_default();
    let extra: Vec<_> = extra
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    let bytes = match format {
        Format::Bmp => {
            let depth = match kind.as_str() {
                "bmp8" => bmp::Depth::Palette,
                "bmp24" => bmp::Depth::Color,
                _ => bmp::Depth::ColorAlpha,
            };
            bmp::encode(image, depth)
        }
        Format::Png => encode_png(image, !kind.starts_with("png24"))?,
        Format::Jpeg => encode_jpeg(image, &jpeg_options(&kind, &extra)?)?,
        Format::Tlg => {
            let version = if kind.starts_with("tlg6") {
                Version::Tlg6
            } else {
                Version::Tlg5
            };
            let tags: Vec<_> = extra
                .iter()
                .map(|(name, value)| (name.clone(), value.to_display()))
                .collect();
            tlg_encode::encode(
                image,
                version,
                !matches!(kind.as_str(), "tlg524" | "tlg624"),
                &tags,
            )?
        }
    };
    engine().storage.borrow_mut().write(&name, &bytes)?;
    Ok(Value::Void)
}

/// 保存するときに指定できる情報の説明。
pub fn save_options(kind: &str) -> Result<Value> {
    let plugins = engine().images.plugins.all();
    if let Some(options) = plugins.iter().find_map(|plugin| plugin.save_options(kind)) {
        return options;
    }
    let script = match Format::find(&kind.to_lowercase()) {
        None => return Ok(Value::Void),
        Some(Format::Bmp | Format::Png) => return Ok(Object::dictionary().into()),
        Some(Format::Jpeg) => include_str!("scripts/jpeg_options.tjs"),
        Some(Format::Tlg) => include_str!("scripts/tlg_options.tjs"),
    };
    engine().evaluate(script)
}

pub fn header(name: &str) -> Result<Value> {
    if storage::extension(name).is_empty() {
        return Err(Error::message(format!("{name} の画像の形式が分かりません")));
    }
    let bytes = engine().storage.borrow_mut().read(name)?;
    let plugin = engine().images.plugins.of_file(name);
    if let Some(header) = plugin.and_then(|plugin| plugin.header(bytes.clone())) {
        return header;
    }
    let information = load::information(&bytes)?;
    let result = Object::dictionary();
    result.define("width", information.width.into());
    result.define("height", information.height.into());
    if let Some(bits) = information.bits {
        result.define("bpp", bits.into());
    }
    if let Some(colors) = information.colors {
        result.define("palette", colors.into());
    }
    for (name, value) in information.notes {
        let name = name.replace("reso_", "resolution ");
        result.define(
            &name,
            value
                .parse::<i64>()
                .map_or_else(|_| value.as_str().into(), Value::from),
        );
    }
    Ok(result.into())
}
