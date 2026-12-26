//! DLL が加える、画面の切り替え効果。

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use krkrz_core::{engine::engine, extension::TransitionOptions as Options};
use krkrz_graphics::{Bitmap, Rect, transition::Renderer};
use krkrz_tjs2::{Error, Result, Value};

use super::{
    object::{self, FAIL, MEMBER_NOT_FOUND, OK, check},
    scan_image,
    value::{self, wide},
};
use crate::runtime::{Arguments, HostFunction, call_virtual, state, with};

// `iTVPTransHandlerProvider` と `iTVPDivisibleTransHandler` の関数の番号。
const ADD_REFERENCE: u32 = 0;
const RELEASE: u32 = 1;
const GET_NAME: u32 = 2;
const START_TRANSITION: u32 = 3;
const START_PROCESS: u32 = 3;
const END_PROCESS: u32 = 4;
const PROCESS: u32 = 5;

/// `StartProcess` と `EndProcess` が、終わったことを知らせる値。
const FINISHED: i32 = 2;

/// 切り替えに使うレイヤーが 1 つだけの効果。
const SIMPLE: u32 = 0;
/// 部分ごとには描けない更新のしかた。本体も対応していない。
const GIVE_UPDATE: u32 = 2;

/// 終わるまで持っておく、DLL の中の作業用のメモリー。
struct Scratch(u32);

impl Scratch {
    fn new(size: u32) -> Self {
        Self(with(|runtime| runtime.allocate(size)))
    }

    fn long(&self, index: u32) -> u32 {
        with(|runtime| runtime.memory().long(self.0 + index * 4))
    }

    fn set_longs(&self, values: &[u32]) {
        with(|runtime| {
            for (index, value) in (0..).zip(values) {
                runtime.memory().set_long(self.0 + index * 4, *value);
            }
        });
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        with(|runtime| runtime.release(self.0));
    }
}

fn provider_name(provider: u32) -> Result<String> {
    let name = Scratch::new(4);
    check(call_virtual(provider, GET_NAME, &[name.0])?)?;
    Ok(wide(name.long(0)).to_string())
}

fn add(arguments: &mut Arguments) -> Result<u64> {
    let provider = arguments.long();
    let name = provider_name(provider)?;
    call_virtual(provider, ADD_REFERENCE, &[])?;
    let start = move |options: &Options| Ok(Box::new(Effect::start(provider, options)?) as Box<dyn Renderer>);
    engine().transitions.add_provider(&name, Rc::new(start));
    Ok(0)
}

fn remove(arguments: &mut Arguments) -> Result<u64> {
    let provider = arguments.long();
    engine().transitions.remove_provider(&provider_name(provider)?);
    call_virtual(provider, RELEASE, &[])?;
    Ok(0)
}

/// 動いている効果。
struct Effect {
    /// `iTVPDivisibleTransHandler`
    handler: u32,
    has_failed: Cell<bool>,
}

impl Effect {
    fn start(provider: u32, options: &Options) -> Result<Self> {
        let shared = create_options(options.values().clone());
        let images = super::system::create_object("iTVPSimpleImageProvider", IMAGE_METHODS);
        let results = Scratch::new(12);
        let (width, height) = (options.size.0 as u32, options.size.1 as u32);
        let arguments = [
            shared,
            images,
            options.layer_type as u32,
            width,
            height,
            width,
            height,
            results.0,
            results.0 + 4,
            results.0 + 8,
        ];
        let answer = call_virtual(provider, START_TRANSITION, &arguments).and_then(check);
        release_options(shared);
        with(|runtime| runtime.release(images));
        answer?;
        let effect = Self {
            handler: results.long(2),
            has_failed: Cell::new(false),
        };
        if effect.handler == 0 {
            return Err(Error::message("DLL が切り替え効果を始められませんでした"));
        }
        if results.long(0) == SIMPLE || results.long(1) == GIVE_UPDATE {
            return Err(Error::message("DLL の切り替え効果の種類には対応していません"));
        }
        Ok(effect)
    }

    /// `elapsed` での処理を始めて `draw` を行い、終わる時刻になったかどうかを返す。
    fn process(&self, elapsed: u64, draw: impl FnOnce() -> Result<()>) -> Result<bool> {
        let time = [elapsed as u32, (elapsed >> 32) as u32];
        let started = check(call_virtual(self.handler, START_PROCESS, &time)?)?;
        draw()?;
        let ended = check(call_virtual(self.handler, END_PROCESS, &[])?)?;
        Ok(started == FINISHED || ended == FINISHED)
    }

    fn draw(&self, images: [(u32, &Bitmap); 2], area: Rect, elapsed: u64) -> Result<Bitmap> {
        let [(before, before_image), (after, after_image)] = images;
        let target = scan_image::blank(area.width(), area.height());
        let data = Scratch::new(52);
        let [left, top, width, height] =
            [area.left, area.top, area.width(), area.height()].map(|value| value as u32);
        data.set_longs(&[
            left, top, width, height, target, 0, 0, before, left, top, after, left, top,
        ]);
        let result = self.process(elapsed, || {
            check(call_virtual(self.handler, PROCESS, &[data.0])?).map(|_| ())
        });
        // 計算せずに、元の画像のどちらかをそのまま使うように求めることがある。
        let drawn = match data.long(4) {
            image if image == before => Some(before_image.crop(area)),
            image if image == after => Some(after_image.crop(area)),
            image => {
                let (left, top) = (data.long(5) as i32, data.long(6) as i32);
                scan_image::to_bitmap(image, Rect::new(left, top, area.width(), area.height()))
            }
        };
        scan_image::release(target);
        result?;
        drawn.ok_or(Error::InvalidObject)
    }

    /// 失敗したことを、1 度だけ記録する。
    fn report(&self, error: &Error) {
        if !self.has_failed.replace(true) {
            engine().log(&format!("DLL の切り替え効果を続けられません: {error}"));
        }
    }
}

impl Renderer for Effect {
    /// 終わる時刻は、DLL だけが知っている。
    fn duration(&self) -> u64 {
        u64::MAX
    }

    fn is_finished(&self, elapsed: u64) -> bool {
        self.process(elapsed, || Ok(())).unwrap_or_else(|error| {
            self.report(&error);
            true
        })
    }

    fn render(&self, before: &Bitmap, after: &Bitmap, area: Rect, elapsed: u64) -> Bitmap {
        let images = [before, after].map(|image| (scan_image::from_bitmap(image), image));
        let result = self.draw(images, area, elapsed);
        images.iter().for_each(|(image, _)| scan_image::release(*image));
        result.unwrap_or_else(|error| {
            self.report(&error);
            after.crop(area)
        })
    }
}

impl Drop for Effect {
    fn drop(&mut self) {
        if self.handler != 0 {
            let _ = call_virtual(self.handler, RELEASE, &[]);
        }
    }
}

/// DLL に渡している、効果の設定 (`iTVPSimpleOptionProvider`)。
#[derive(Default)]
struct SharedOptions(RefCell<HashMap<u32, OptionValues>>);

struct OptionValues {
    values: Value,
    references: u32,
    /// 最後に渡した文字列 (`tTJSString`)。
    text: u32,
}

fn create_options(values: Value) -> u32 {
    let object = super::system::create_object("iTVPSimpleOptionProvider", OPTION_METHODS);
    let options = OptionValues {
        values,
        references: 1,
        text: 0,
    };
    state::<SharedOptions>().0.borrow_mut().insert(object, options);
    object
}

fn release_options(object: u32) {
    let shared = state::<SharedOptions>();
    let mut shared = shared.0.borrow_mut();
    let Some(options) = shared.get_mut(&object) else {
        return;
    };
    options.references -= 1;
    if options.references == 0 {
        let removed = shared.remove(&object);
        with(|runtime| {
            runtime.release_string(removed.as_ref().map_or(0, |options| options.text));
            runtime.release(object);
        });
    }
}

/// 名前の付いた設定の値を `write` で渡す。引数は、名前と、値を書き込む場所の順。
fn read_option(
    arguments: &mut Arguments,
    accepts_void: bool,
    write: impl FnOnce(u32, u32, &Value) -> Result<()>,
) -> Result<u64> {
    let (this, name, target) = (
        arguments.long(),
        wide(arguments.long()).to_string(),
        arguments.long(),
    );
    let values = {
        let shared = state::<SharedOptions>();
        let shared = shared.0.borrow();
        shared.get(&this).map(|options| options.values.clone())
    };
    let object = values.as_ref().and_then(Value::as_object);
    let value = object
        .and_then(|object| object.get(&name).ok())
        .unwrap_or_default();
    if value.is_void() && !accepts_void {
        return Ok(MEMBER_NOT_FOUND);
    }
    if target == 0 {
        return Ok(OK);
    }
    Ok(write(this, target, &value).map_or(FAIL, |()| OK))
}

const OPTION_METHODS: &[HostFunction] = &[
    // AddRef
    |a| {
        if let Some(options) = state::<SharedOptions>().0.borrow_mut().get_mut(&a.long()) {
            options.references += 1;
        }
        Ok(OK)
    },
    // Release
    |a| {
        release_options(a.long());
        Ok(OK)
    },
    // GetAsNumber
    |a| {
        read_option(a, false, |_, target, value| {
            let number = value.int()?;
            with(|runtime| runtime.memory().write(target, number.to_le_bytes()));
            Ok(())
        })
    },
    // GetAsString
    |a| {
        read_option(a, false, |this, target, value| {
            let content = value.string()?;
            let shared = state::<SharedOptions>();
            let mut shared = shared.0.borrow_mut();
            let options = shared.get_mut(&this).ok_or(Error::InvalidObject)?;
            with(|runtime| {
                runtime.release_string(options.text);
                options.text = runtime.create_string(content.units());
                let address = runtime.text_address(options.text);
                runtime.memory().set_long(target, address);
            });
            Ok(())
        })
    },
    // GetValue
    |a| {
        read_option(a, true, |_, target, value| {
            value::assign(target, value);
            Ok(())
        })
    },
    // Reserved2
    |a| {
        a.long();
        Ok(FAIL)
    },
    // GetDispatchObject
    |a| {
        let (this, target) = (a.long(), a.long());
        let values = {
            let shared = state::<SharedOptions>();
            let shared = shared.0.borrow();
            shared.get(&this).map(|options| options.values.clone())
        };
        let Some(object) = values.as_ref().and_then(Value::as_object) else {
            return Ok(FAIL);
        };
        if target != 0 {
            let address = object::reference(object);
            with(|runtime| runtime.memory().set_long(target, address));
        }
        Ok(OK)
    },
];

const IMAGE_METHODS: &[HostFunction] = &[
    // LoadImage
    |a| {
        a.long();
        let name = wide(a.long()).to_string();
        let image = scan_image::load(&name, a);
        let target = a.long();
        let Ok(image) = image else {
            return Ok(FAIL);
        };
        if target == 0 {
            scan_image::release(image);
        } else {
            with(|runtime| runtime.memory().set_long(target, image));
        }
        Ok(OK)
    },
];

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    (
        "void ::TVPAddTransHandlerProvider(iTVPTransHandlerProvider *)",
        add,
    ),
    (
        "void ::TVPRemoveTransHandlerProvider(iTVPTransHandlerProvider *)",
        remove,
    ),
];
