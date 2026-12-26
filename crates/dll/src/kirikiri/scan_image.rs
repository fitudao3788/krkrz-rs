//! 1 行ずつ読み書きする画像 (`iTVPScanLineProvider`)。

use std::{cell::RefCell, collections::HashMap};

use krkrz_core::engine;
use krkrz_graphics::{Bitmap, PixelMode, Rect, load};
use krkrz_tjs2::{Error, Result};

use super::{
    object::{FAIL, OK},
    value::text,
};
use crate::runtime::{Arguments, HostFunction, state, with};

#[derive(Default)]
struct Images(RefCell<HashMap<u32, Image>>);

struct Image {
    width: i32,
    height: i32,
    /// 1 画素のバイト数。
    depth: u32,
    pitch: u32,
    data: u32,
    references: u32,
}

/// 参照が 1 つある画像を作る。`fill` は、画素を 0 で埋めた場所に書き込む。
fn create((width, height): (i32, i32), depth: u32, fill: impl FnOnce(&mut [u8], usize)) -> u32 {
    let pitch = (width as u32 * depth).next_multiple_of(4);
    let object = super::system::create_object("iTVPScanLineProvider", METHODS);
    let data = with(|runtime| {
        let size = pitch * height as u32;
        let data = runtime.allocate(size);
        if let Some(bytes) = runtime.memory().slice_mut(data, size) {
            fill(bytes, pitch as usize);
        }
        data
    });
    let image = Image {
        width,
        height,
        depth,
        pitch,
        data,
        references: 1,
    };
    state::<Images>().0.borrow_mut().insert(object, image);
    object
}

pub fn from_bitmap(bitmap: &Bitmap) -> u32 {
    create((bitmap.width(), bitmap.height()), 4, |bytes, _| {
        let pixels = bytes.as_chunks_mut().0;
        for (target, pixel) in pixels.iter_mut().zip(bitmap.pixels()) {
            *target = pixel.to_le_bytes();
        }
    })
}

pub fn blank(width: i32, height: i32) -> u32 {
    create((width, height), 4, |_, _| {})
}

/// 32 ビットの画像の、`area` の部分を取り出す。
pub fn to_bitmap(object: u32, area: Rect) -> Option<Bitmap> {
    let images = state::<Images>();
    let images = images.0.borrow();
    let image = images.get(&object).filter(|image| image.depth == 4)?;
    let whole = with(|runtime| {
        let bytes = runtime
            .memory()
            .slice(image.data, image.pitch * image.height as u32)?;
        let pixels = bytes.as_chunks().0.iter().map(|pixel| u32::from_le_bytes(*pixel));
        Some(Bitmap::from_pixels(image.width, image.height, pixels.collect()))
    })?;
    Some(if area == whole.bounds() {
        whole
    } else {
        whole.crop(area)
    })
}

pub fn release(object: u32) {
    let images = state::<Images>();
    let mut images = images.0.borrow_mut();
    let Some(image) = images.get_mut(&object) else {
        return;
    };
    image.references -= 1;
    if image.references == 0 {
        let data = image.data;
        images.remove(&object);
        with(|runtime| {
            runtime.release(data);
            runtime.release(object);
        });
    }
}

/// 足りない分は、画像を並べて埋める。
fn tiled(source: (i32, i32), wanted: (u32, u32), mut copy: impl FnMut(usize, usize, usize)) {
    let size = target_size(source, wanted);
    for y in 0..size.1 {
        for x in 0..size.0 {
            copy(
                x as usize,
                y as usize,
                (y % source.1 * source.0 + x % source.0) as usize,
            );
        }
    }
}

fn target_size(source: (i32, i32), wanted: (u32, u32)) -> (i32, i32) {
    (source.0.max(wanted.0 as i32), source.1.max(wanted.1 as i32))
}

/// ファイルから画像を作る。引数は、1 画素のビット数、透明にする色、少なくとも必要な幅と高さの順。
pub fn load(name: &str, arguments: &mut Arguments) -> Result<u32> {
    let (bits, color_key) = (arguments.long(), arguments.long());
    let wanted = (arguments.long(), arguments.long());
    let images = &engine().images;
    match bits {
        8 => {
            let mask = load::load_mask(&images.read(name)?, PixelMode::Gray)?;
            let source = (mask.width(), mask.height());
            Ok(create(target_size(source, wanted), 1, |bytes, pitch| {
                tiled(source, wanted, |x, y, from| {
                    bytes[y * pitch + x] = mask.pixels()[from]
                });
            }))
        }
        32 => {
            let loaded = images.load(name, color_key)?;
            let bitmap = loaded.bitmap();
            let source = (bitmap.width(), bitmap.height());
            Ok(create(target_size(source, wanted), 4, |bytes, pitch| {
                tiled(source, wanted, |x, y, from| {
                    let start = y * pitch + x * 4;
                    bytes[start..start + 4].copy_from_slice(&bitmap.pixels()[from].to_le_bytes());
                });
            }))
        }
        _ => Err(Error::InvalidParameter),
    }
}

fn read(arguments: &mut Arguments, field: fn(&Image) -> u32) -> Result<u64> {
    let (this, target) = (arguments.long(), arguments.long());
    let value = state::<Images>().0.borrow().get(&this).map(field);
    Ok(write_long(target, value))
}

/// `value` がなければ、失敗を返す。
fn write_long(target: u32, value: Option<u32>) -> u64 {
    let Some(value) = value else {
        return FAIL;
    };
    if target != 0 {
        with(|runtime| runtime.memory().set_long(target, value));
    }
    OK
}

fn scan_line(arguments: &mut Arguments) -> Result<u64> {
    let (this, line, target) = (arguments.long(), arguments.int(), arguments.long());
    let images = state::<Images>();
    let images = images.0.borrow();
    let image = images
        .get(&this)
        .filter(|image| (0..image.height).contains(&line));
    Ok(write_long(
        target,
        image.map(|image| image.data + image.pitch * line as u32),
    ))
}

const METHODS: &[HostFunction] = &[
    // AddRef
    |a| {
        if let Some(image) = state::<Images>().0.borrow_mut().get_mut(&a.long()) {
            image.references += 1;
        }
        Ok(OK)
    },
    // Release
    |a| {
        release(a.long());
        Ok(OK)
    },
    // GetWidth
    |a| read(a, |image| image.width as u32),
    // GetHeight
    |a| read(a, |image| image.height as u32),
    // GetPixelFormat
    |a| read(a, |image| image.depth * 8),
    // GetPitchBytes
    |a| read(a, |image| image.pitch),
    // GetScanLine
    scan_line,
    // GetScanLineForWrite
    scan_line,
];

pub const FUNCTIONS: &[(&str, HostFunction)] = &[(
    "iTVPScanLineProvider * ::TVPSLPLoadImage(const ttstr &,tjs_int,tjs_uint32,tjs_uint,tjs_uint)",
    |a| {
        let name = text(a.long()).to_string();
        load(&name, a).map(u64::from)
    },
)];
