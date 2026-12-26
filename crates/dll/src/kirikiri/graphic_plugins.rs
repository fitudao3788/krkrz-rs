//! DLL が登録する、画像の読み込みと保存の処理。

use std::{cell::RefCell, collections::HashMap, io, rc::Rc};

use krkrz_core::{ImagePlugin, engine::engine};
use krkrz_graphics::{Bitmap, Picture};
use krkrz_tjs2::{Error, Result, Value};

use super::{
    object,
    value::{assign_text, text},
};
use crate::{
    runtime::{Arguments, Cleanup, HostFunction, call, state, with},
    windows::stream,
};

/// 読み込みの途中の画像。
#[derive(Default)]
struct Loading {
    width: u32,
    height: u32,
    pixels: u32,
    tags: HashMap<String, String>,
}

#[derive(Default)]
struct State {
    /// 入れ子になった読み込みは、後ろに積む。
    loading: RefCell<Vec<Loading>>,
    callbacks: RefCell<u32>,
}

fn loading<T>(operation: impl FnOnce(&mut Loading) -> T) -> Result<T> {
    let state = state::<State>();
    let mut loading = state.loading.borrow_mut();
    let current = loading
        .last_mut()
        .ok_or_else(|| Error::message("画像の読み込み中ではありません"))?;
    Ok(operation(current))
}

/// `tTVPGraphicScanLineCallback` と同じく、行の先頭を返す。
fn line(pixels: u32, width: u32, height: u32, y: i32) -> u64 {
    match u32::try_from(y) {
        Ok(y) if y < height && pixels != 0 => u64::from(pixels + y * width * 4),
        _ => 0,
    }
}

/// DLL に渡すコールバック。最初の引数は使わない。
const CALLBACKS: &[HostFunction] = &[
    // 大きさ
    |a| {
        let (_, width, height) = (a.long(), a.long(), a.long());
        let size = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(4))
            .filter(|size| *size > 0)
            .ok_or_else(|| Error::message("画像の大きさが正しくありません"))?;
        let pixels = with(|runtime| runtime.allocate(size));
        loading(|loading| {
            (loading.width, loading.height, loading.pixels) = (width, height, pixels);
        })?;
        Ok(0)
    },
    // 読み込む行
    |a| {
        let (_, y) = (a.long(), a.int());
        loading(|loading| line(loading.pixels, loading.width, loading.height, y))
    },
    // 付いている情報
    |a| {
        let (_, name, value) = (a.long(), text(a.long()), text(a.long()));
        loading(|loading| loading.tags.insert(name.to_string(), value.to_string()))?;
        Ok(0)
    },
    // 保存する行。呼び出しのたびに、大きさと場所を `callbackdata` から読む。
    |a| {
        let (data, y) = (a.long(), a.int());
        let [pixels, width, height] = with(|runtime| [0, 4, 8].map(|at| runtime.memory().long(data + at)));
        Ok(line(pixels, width, height, y))
    },
];

const SIZE: u32 = 0;
const SCAN_LINE: u32 = 1;
const META: u32 = 2;
const SAVE_LINE: u32 = 3;

fn callback(number: u32) -> u32 {
    let state = state::<State>();
    let mut table = state.callbacks.borrow_mut();
    with(|runtime| {
        if *table == 0 {
            *table = runtime.table("GraphicCallbacks", Cleanup::Caller, CALLBACKS);
        }
        runtime.memory().long(*table + number * 4)
    })
}

/// 登録された処理。
#[derive(Clone, Copy)]
struct Handler {
    load: u32,
    header: u32,
    save: u32,
    accept: u32,
    data: u32,
}

/// DLL の関数に渡す `ttstr`。捨てるときに解放する。
struct GuestString(u32);

impl GuestString {
    fn new(content: &str) -> Self {
        let address = with(|runtime| runtime.allocate(4));
        assign_text(address, &content.encode_utf16().collect::<Vec<_>>());
        Self(address)
    }
}

impl Drop for GuestString {
    fn drop(&mut self) {
        assign_text(self.0, &[]);
        with(|runtime| runtime.release(self.0));
    }
}

/// `iTJSDispatch2 **` を渡して呼び、書かれた辞書を受け取る。
fn with_dictionary(operate: impl FnOnce(u32) -> Result<u64>) -> Result<(u64, Value)> {
    let slot = with(|runtime| runtime.allocate(4));
    let result = operate(slot);
    let address = with(|runtime| {
        let address = runtime.memory().long(slot);
        runtime.release(slot);
        address
    });
    let value = object::find(address).map_or(Value::Void, Value::from);
    object::release(address);
    Ok((result?, value))
}

impl Handler {
    /// `kind` の形式で保存できるか。できるなら、指定できる情報の説明も返す。
    fn accepts(self, extension: &str, kind: &str) -> Result<Option<Value>> {
        if self.save == 0 {
            return Ok(None);
        }
        if self.accept == 0 {
            let is_same = kind.trim_start_matches('.') == extension.trim_start_matches('.');
            return Ok(is_same.then_some(Value::Void));
        }
        let kind = GuestString::new(kind);
        let (answer, options) = with_dictionary(|slot| call(self.accept, &[self.data, kind.0, slot]))?;
        Ok((answer & 0xff != 0).then_some(options))
    }

    fn load_picture(self, bytes: Vec<u8>) -> Result<Picture> {
        const NO_KEY: u32 = u32::MAX;
        const NORMAL: u32 = 0;
        let source = stream::create(bytes, None);
        let arguments = [
            self.data,
            0,
            callback(SIZE),
            callback(SCAN_LINE),
            callback(META),
            source,
            NO_KEY,
            NORMAL,
        ];
        state::<State>().loading.borrow_mut().push(Loading::default());
        let loaded = call(self.load, &arguments);
        let result = state::<State>().loading.borrow_mut().pop().unwrap_or_default();
        stream::release_reference(source)?;

        let size = result.width * result.height * 4;
        let bitmap = (result.pixels != 0).then(|| {
            let mut bitmap = Bitmap::new(result.width as i32, result.height as i32, 0);
            with(|runtime| {
                let bytes = runtime.memory().slice(result.pixels, size).unwrap_or_default();
                for (pixel, bytes) in bitmap.pixels_mut().iter_mut().zip(bytes.as_chunks().0) {
                    *pixel = u32::from_le_bytes(*bytes);
                }
                runtime.release(result.pixels);
            });
            bitmap
        });
        loaded?;
        let bitmap = bitmap.ok_or_else(|| Error::message("DLL が画像を返しません"))?;
        Ok(Picture {
            bitmap,
            has_alpha: true,
            tags: result.tags,
        })
    }

    fn save_picture(self, image: &Bitmap, kind: &str) -> Result<Vec<u8>> {
        let (width, height) = (image.width() as u32, image.height() as u32);
        let bytes: Vec<u8> = image
            .pixels()
            .iter()
            .flat_map(|pixel| pixel.to_le_bytes())
            .collect();
        // 先頭に、行を返すコールバックが読む 3 つの値を置く。
        let block = with(|runtime| {
            let block = runtime.allocate(12 + bytes.len() as u32);
            for (at, value) in [(0, block + 12), (4, width), (8, height)] {
                runtime.memory().set_long(block + at, value);
            }
            runtime.memory().write_all(block + 12, &bytes);
            block
        });
        let target = stream::create(Vec::new(), None);
        let kind = GuestString::new(kind);
        let arguments = [
            self.data,
            block,
            target,
            kind.0,
            width,
            height,
            callback(SAVE_LINE),
            0,
        ];
        let saved = call(self.save, &arguments);
        let content = stream::content(target);
        with(|runtime| runtime.release(block));
        stream::release_reference(target)?;
        saved?;
        Ok(content)
    }
}

struct Plugin {
    extension: String,
    handler: Handler,
}

impl ImagePlugin for Plugin {
    fn load(&self, bytes: Vec<u8>) -> io::Result<Picture> {
        let picture = self.handler.load_picture(bytes);
        picture.map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))
    }

    fn header(&self, bytes: Vec<u8>) -> Option<Result<Value>> {
        let handler = self.handler;
        (handler.header != 0).then(|| {
            let source = stream::create(bytes, None);
            let answer = with_dictionary(|slot| call(handler.header, &[handler.data, source, slot]));
            stream::release_reference(source)?;
            Ok(answer?.1)
        })
    }

    fn save(&self, image: &Bitmap, kind: &str) -> Option<Result<Vec<u8>>> {
        match self.handler.accepts(&self.extension, kind) {
            Ok(options) => options.map(|_| self.handler.save_picture(image, kind)),
            Err(error) => Some(Err(error)),
        }
    }

    fn save_options(&self, kind: &str) -> Option<Result<Value>> {
        self.handler.accepts(&self.extension, kind).transpose()
    }
}

/// `ttstr &` と、5 つの値。
fn registration(arguments: &mut Arguments) -> (String, Handler) {
    let extension = text(arguments.long()).to_string();
    let handler = Handler {
        load: arguments.long(),
        header: arguments.long(),
        save: arguments.long(),
        accept: arguments.long(),
        data: arguments.long(),
    };
    (extension, handler)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    (
        "void ::TVPRegisterGraphicLoadingHandler(const ttstr &,tTVPGraphicLoadingHandlerForPlugin,tTVPGraphicHeaderLoadingHandlerForPlugin,tTVPGraphicSaveHandlerForPlugin,tTVPGraphicAcceptSaveHandler,void *)",
        |a| {
            let (extension, handler) = registration(a);
            let plugin = Plugin {
                extension: extension.clone(),
                handler,
            };
            engine().images.plugins.register(&extension, Rc::new(plugin));
            Ok(0)
        },
    ),
    (
        "void ::TVPUnregisterGraphicLoadingHandler(const ttstr &,tTVPGraphicLoadingHandlerForPlugin,tTVPGraphicHeaderLoadingHandlerForPlugin,tTVPGraphicSaveHandlerForPlugin,tTVPGraphicAcceptSaveHandler,void *)",
        |a| {
            let (extension, _) = registration(a);
            engine().images.plugins.unregister(&extension);
            Ok(0)
        },
    ),
];
