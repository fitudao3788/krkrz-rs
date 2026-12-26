//! 名前を指定した画像の読み込み。

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    io,
    rc::Rc,
    sync::mpsc::{Receiver, channel},
};

use krkrz_graphics::{
    Bitmap, Mask, Picture, PixelMode, Rect,
    load::{self, Outline},
};

use crate::{ImagePlugins, engine::engine, storage, threads::run_in_background};

const EXTENSIONS: &[&str] = &[
    "bmp", "dib", "jpeg", "jpg", "jif", "jxr", "png", "tlg", "tlg5", "tlg6",
];
/// 読み込み済みの画像を残しておく量。指定がないときに使う。
const CACHE_BYTES: usize = 192 << 20;

/// 色の指定なし。
pub const NO_COLOR_KEY: u32 = 0x1fff_ffff;

/// これより画素の多い画像は、使うときまで裏で展開する。
const BACKGROUND_PIXELS: i64 = 1 << 17;

/// 読み込んだ画像。画素は、裏で展開している途中のことがある。
pub struct LoadedImage {
    bounds: Rect,
    pub tags: HashMap<String, String>,
    pub province: Option<String>,
    bitmap: OnceCell<Bitmap>,
    decoding: Cell<Option<Receiver<io::Result<Picture>>>>,
}

impl LoadedImage {
    fn new(picture: Picture, province: Option<String>) -> Self {
        Self {
            bounds: picture.bitmap.bounds(),
            tags: picture.tags,
            province,
            bitmap: picture.bitmap.into(),
            decoding: Cell::default(),
        }
    }

    /// 展開を裏で始める。
    fn start(path: &str, bytes: Vec<u8>, outline: Outline, province: Option<String>) -> Self {
        let (sender, receiver) = channel();
        let path = path.to_owned();
        run_in_background(move || {
            let picture =
                load::load(&bytes).map_err(|error| io::Error::new(error.kind(), format!("{path}: {error}")));
            // 受け手がないのは、使われずに捨てられたとき。
            let _ = sender.send(picture);
        });
        Self {
            bounds: outline.bounds,
            tags: outline.tags,
            province,
            bitmap: OnceCell::new(),
            decoding: Cell::new(Some(receiver)),
        }
    }

    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    fn byte_count(&self) -> usize {
        self.bounds.width() as usize * self.bounds.height() as usize * 4
    }

    /// 展開が終わるのを待つ。壊れていて展開できなければ、記録に残して透明な画像にする。
    pub fn bitmap(&self) -> &Bitmap {
        self.bitmap.get_or_init(|| {
            let received = self.decoding.take().and_then(|decoding| decoding.recv().ok());
            match received {
                Some(Ok(picture)) if picture.bitmap.bounds() == self.bounds => return picture.bitmap,
                Some(Err(error)) => engine().log(&error.to_string()),
                _ => engine().log("画像の展開が異常終了しました"),
            }
            Bitmap::new(self.bounds.width(), self.bounds.height(), 0)
        })
    }
}

/// 量を自動で決める、`graphicCacheLimit` の値。
pub const AUTOMATIC_LIMIT: i64 = -1;

pub struct Images {
    /// 最近使ったものほど後ろにある。
    cache: RefCell<Vec<(String, Rc<LoadedImage>)>>,
    limit: Cell<i64>,
    pub plugins: ImagePlugins,
}

impl Default for Images {
    fn default() -> Self {
        Self {
            cache: RefCell::default(),
            limit: Cell::new(AUTOMATIC_LIMIT),
            plugins: ImagePlugins::default(),
        }
    }
}

fn not_found(name: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("画像 {name} が見つかりません"))
}

impl Images {
    /// 拡張子が省略されていれば補って探す。
    pub fn find(&self, name: &str) -> Option<String> {
        let engine = engine();
        let mut storage = engine.storage.borrow_mut();
        storage.find(name).or_else(|| {
            let added = self.plugins.extensions();
            let mut extensions = EXTENSIONS.iter().copied().chain(added.iter().map(String::as_str));
            extensions.find_map(|extension| storage.find(&format!("{name}.{extension}")))
        })
    }

    pub fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let path = self.find(name).ok_or_else(|| not_found(name))?;
        engine().storage.borrow_mut().read(&path)
    }

    pub fn load(&self, name: &str, color_key: u32) -> io::Result<Rc<LoadedImage>> {
        let path = self.find(name).ok_or_else(|| not_found(name))?;
        let key = format!("{path}|{color_key}");
        let cached = {
            let mut cache = self.cache.borrow_mut();
            cache
                .iter()
                .position(|(cached, _)| *cached == key)
                .map(|position| {
                    let entry = cache.remove(position);
                    let image = entry.1.clone();
                    cache.push(entry);
                    image
                })
        };
        if let Some(image) = cached {
            return Ok(image);
        }
        let image = Rc::new(
            self.decode(&path, color_key)
                .map_err(|error| io::Error::new(error.kind(), format!("{name}: {error}")))?,
        );
        self.cache.borrow_mut().push((key, image.clone()));
        self.trim();
        Ok(image)
    }

    pub fn limit(&self) -> i64 {
        self.limit.get()
    }

    pub fn set_limit(&self, limit: i64) {
        self.limit.set(limit);
        self.trim();
    }

    /// 前もって読み込む。`limit` バイトを読むか、時刻 `deadline` を過ぎたらやめる。
    pub fn preload(&self, names: &[String], limit: usize, deadline: Option<u64>) {
        let mut total = 0;
        for name in names {
            let is_late = deadline.is_some_and(|deadline| engine().platform.now() >= deadline);
            if is_late || total >= limit {
                return;
            }
            // 見つからない画像は、使うときにエラーになる。
            if let Ok(image) = self.load(name, NO_COLOR_KEY) {
                total += image.byte_count();
            }
        }
    }

    /// 古いものから捨てて、決めた量に収める。
    fn trim(&self) {
        let limit = usize::try_from(self.limit.get()).unwrap_or(CACHE_BYTES);
        let mut cache = self.cache.borrow_mut();
        let mut total = 0;
        let kept = cache.iter().rev().take_while(|(_, image)| {
            total += image.byte_count();
            total <= limit
        });
        let surplus = cache.len() - kept.count();
        cache.drain(..surplus);
    }

    fn decode(&self, path: &str, color_key: u32) -> io::Result<LoadedImage> {
        let engine = engine();
        let bytes = engine.storage.borrow_mut().read(path)?;
        let base = storage::without_extension(path);
        // `名前_m` は不透明度、`名前_p` は領域を表す画像。
        let companion = |suffix: &str| self.find(&format!("{}{suffix}", storage::file_name(base)));
        let (mask, province) = (companion("_m"), companion("_p"));
        let plugin = self.plugins.of_file(path);
        let is_plain = plugin.is_none() && mask.is_none() && color_key > 0x00ff_ffff;
        let is_large = |outline: &Outline| {
            i64::from(outline.bounds.width()) * i64::from(outline.bounds.height()) >= BACKGROUND_PIXELS
        };
        if is_plain && let Some(outline) = load::outline(&bytes).filter(is_large) {
            return Ok(LoadedImage::start(path, bytes, outline, province));
        }
        let mut picture = match plugin {
            Some(plugin) => plugin.load(bytes)?,
            None => load::load(&bytes)?,
        };
        if let Some(mask) = mask {
            let mask = load::load_mask(&engine.storage.borrow_mut().read(&mask)?, PixelMode::Gray)?;
            let bounds = picture.bitmap.bounds();
            picture.bitmap.combine(0, 0, &mask, bounds, |line, mask| {
                for (pixel, mask) in line.iter_mut().zip(mask) {
                    *pixel = *pixel & 0x00ff_ffff | u32::from(*mask) << 24;
                }
            });
            picture.has_alpha = true;
        }
        if color_key <= 0x00ff_ffff {
            for pixel in picture.bitmap.pixels_mut() {
                *pixel = *pixel & 0x00ff_ffff | (u32::from(*pixel & 0x00ff_ffff != color_key) * 0xff00_0000);
            }
        }
        Ok(LoadedImage::new(picture, province))
    }

    pub fn load_province(&self, name: &str) -> io::Result<Mask> {
        load::load_mask(&self.read(name)?, PixelMode::Index)
    }

    pub fn clear(&self) {
        self.cache.borrow_mut().clear();
    }
}
