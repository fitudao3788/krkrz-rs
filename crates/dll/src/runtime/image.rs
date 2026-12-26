//! DLL のファイルを読み込み、動かせる状態にする。

use std::{collections::HashMap, ops::Range, path::PathBuf};

use krkrz_tjs2::{Error, Result};

use super::{Heap, Runtime, THREAD_STORAGE, call, threads::LocalTemplate, with};
use crate::code::Code;

/// 読み込んだ DLL。
pub struct Module {
    /// 拡張子を除いた、小文字の名前。
    pub name: String,
    pub range: Range<u32>,
    exports: HashMap<String, u32>,
}

impl Module {
    /// アドレスは、命令のある場所を指す。
    pub fn export(&self, name: &str) -> Option<u32> {
        // 引数の大きさなどの飾りが付いていることがある。
        self.exports.get(name).copied().or_else(|| {
            let decorated = self.exports.iter().find(|(key, _)| {
                let key = key.trim_start_matches('_');
                key.split('@').next() == Some(name)
            });
            decorated.map(|(_, address)| *address)
        })
    }
}

struct Section {
    address: u32,
    size: u32,
    file: Range<usize>,
    has_code: bool,
}

struct Image<'a> {
    file: &'a [u8],
    preferred: u32,
    size: u32,
    entry: u32,
    sections: Vec<Section>,
    /// 輸出、輸入などの表の、場所と大きさ。
    tables: Vec<(u32, u32)>,
}

const EXPORTS: usize = 0;
const IMPORTS: usize = 1;
const RELOCATIONS: usize = 5;
const THREADS: usize = 9;

fn invalid() -> Error {
    Error::message("DLL の形式が正しくありません")
}

fn long_at(bytes: &[u8], offset: usize) -> Result<u32> {
    let part = bytes.get(offset..).and_then(|bytes| bytes.first_chunk());
    part.map(|bytes| u32::from_le_bytes(*bytes)).ok_or_else(invalid)
}

fn word_at(bytes: &[u8], offset: usize) -> Result<usize> {
    Ok(long_at(bytes, offset)? as usize & 0xffff)
}

impl<'a> Image<'a> {
    fn parse(file: &'a [u8]) -> Result<Self> {
        const I386: usize = 0x14c;
        const HAS_CODE: u32 = 0x20 | 0x2000_0000;
        let head = long_at(file, 0x3c)? as usize;
        if !file.starts_with(b"MZ") || file.get(head..head + 4) != Some(b"PE\0\0") {
            return Err(invalid());
        }
        if word_at(file, head + 4)? != I386 {
            return Err(Error::message("32 ビットでない DLL には対応していません"));
        }
        let count = word_at(file, head + 6)?;
        let options = head + 24;
        let options_size = word_at(file, head + 20)?;
        let table_count = (long_at(file, options + 92)? as usize).min(16);
        let tables = (0..table_count).map(|index| {
            let place = options + 96 + index * 8;
            Ok((long_at(file, place)?, long_at(file, place + 4)?))
        });
        let sections = (0..count).map(|index| {
            let place = options + options_size + index * 40;
            let [size, address, file_size, offset] =
                [8, 12, 16, 20].map(|part| long_at(file, place + part).unwrap_or(0));
            let start = (offset as usize).min(file.len());
            Ok(Section {
                address,
                size: size.max(file_size),
                file: start..(start + file_size as usize).min(file.len()),
                has_code: long_at(file, place + 36)? & HAS_CODE != 0,
            })
        });
        Ok(Self {
            file,
            preferred: long_at(file, options + 28)?,
            size: long_at(file, options + 56)?,
            entry: long_at(file, options + 16)?,
            sections: sections.collect::<Result<_>>()?,
            tables: tables.collect::<Result<_>>()?,
        })
    }

    fn table(&self, index: usize) -> Option<(u32, u32)> {
        self.tables
            .get(index)
            .copied()
            .filter(|(address, _)| *address != 0)
    }
}

fn text(runtime: &mut Runtime, address: u32) -> String {
    String::from_utf8_lossy(&runtime.memory().narrow_text(address)).into_owned()
}

/// アドレスを直し、直した場所にあった値を返す。
fn relocate(runtime: &mut Runtime, base: u32, image: &Image) -> Vec<u32> {
    const LONG: u16 = 3;
    let mut values = Vec::new();
    let Some((start, size)) = image.table(RELOCATIONS) else {
        return values;
    };
    let memory = runtime.memory();
    let distance = base.wrapping_sub(image.preferred);
    let (mut place, end) = (base + start, base + start + size);
    while place + 8 <= end {
        let (page, length) = (memory.long(place), memory.long(place + 4));
        if length < 8 {
            break;
        }
        for item in (place + 8..place + length).step_by(2) {
            let item = memory.word(item);
            if item >> 12 == LONG {
                let target = base + page + u32::from(item & 0xfff);
                let value = memory.long(target).wrapping_add(distance);
                memory.set_long(target, value);
                values.push(value);
            }
        }
        place += length;
    }
    values
}

/// DLL が使う関数をつなぐ。
///
/// 備えていない `KERNEL32` の関数は、呼ばれないことも多いので、呼ばれるまで問題にしない。
/// ほかのもの (ウィンドウや描画など) は、DLL の働きに欠かせないので、読み込みを断る。
fn link_imports(runtime: &mut Runtime, base: u32, image: &Image) -> Result<()> {
    const BY_NUMBER: u32 = 0x8000_0000;
    let Some((start, _)) = image.table(IMPORTS) else {
        return Ok(());
    };
    let mut place = base + start;
    loop {
        let [names, library, targets] = [0, 12, 16].map(|part| runtime.memory().long(place + part));
        if library == 0 {
            return Ok(());
        }
        let library = text(runtime, base + library);
        let is_basic = library.eq_ignore_ascii_case("kernel32.dll");
        let names = if names == 0 { targets } else { names };
        for index in 0.. {
            let item = runtime.memory().long(base + names + index * 4);
            if item == 0 {
                break;
            }
            let name = if item & BY_NUMBER != 0 {
                format!("{library}#{}", item & 0xffff)
            } else {
                text(runtime, base + item + 2)
            };
            if !is_basic && runtime.find_function(&name).is_none() {
                return Err(Error::message(format!("{library} の関数 {name} が要ります")));
            }
            let function = runtime.function(&name);
            runtime.memory().set_long(base + targets + index * 4, function);
        }
        place += 20;
    }
}

fn read_exports(runtime: &mut Runtime, base: u32, image: &Image) -> HashMap<String, u32> {
    let Some((start, size)) = image.table(EXPORTS) else {
        return HashMap::new();
    };
    let table = base + start;
    let [count, functions, names, numbers] = [24, 28, 32, 36].map(|part| runtime.memory().long(table + part));
    let exports = (0..count).map(|index| {
        let name = runtime.memory().long(base + names + index * 4);
        let number = runtime.memory().word(base + numbers + index * 2);
        let address = runtime.memory().long(base + functions + u32::from(number) * 4);
        (text(runtime, base + name), address)
    });
    exports
        // 表の中を指すものは、別の DLL への転送。
        .filter(|(_, address)| !(start..start + size).contains(address))
        .map(|(name, address)| (name, base + address))
        .collect()
}

/// スレッドごとの変数の初期値を写し、初期化の関数を返す。
fn prepare_threads(runtime: &mut Runtime, base: u32, image: &Image) -> Vec<u32> {
    let Some((start, _)) = image.table(THREADS) else {
        return Vec::new();
    };
    let table = base + start;
    let memory = runtime.memory();
    let [first, last, index, callbacks, zeros] = [0, 4, 8, 12, 16].map(|part| memory.long(table + part));
    let block = runtime.allocate((last - first + zeros).max(4));
    let number = runtime.modules.len() as u32;
    runtime.threads.templates.push(LocalTemplate {
        number,
        first,
        size: last - first,
        zeros,
    });
    let storage = runtime.machine.registers.thread_area + THREAD_STORAGE;
    let memory = runtime.memory();
    memory.copy(first, block, last - first);
    memory.set_long(storage + number * 4, block);
    memory.set_long(index, number);
    if callbacks == 0 {
        return Vec::new();
    }
    let addresses = (0..).map(|index| memory.long(callbacks + index * 4));
    addresses.take_while(|address| *address != 0).collect()
}

/// 読み込んで初期化し、V2Link などの関数を使えるようにする。中間コードは `cache` に残す。
pub fn load(name: &str, file: &[u8], cache: Option<PathBuf>) -> Result<()> {
    const ATTACH: u32 = 1;
    let image = Image::parse(file)?;
    let prepared = with(|runtime| {
        let base = Heap::pages(runtime.memory(), image.size)
            .ok_or_else(|| Error::message("DLL を読み込むメモリーが足りません"))?;
        for section in &image.sections {
            let bytes = &image.file[section.file.clone()];
            let size = bytes
                .len()
                .min(image.size.saturating_sub(section.address) as usize);
            runtime.memory().write_all(base + section.address, &bytes[..size]);
        }
        let pointers = relocate(runtime, base, &image);
        link_imports(runtime, base, &image)?;
        let exports = read_exports(runtime, base, &image);
        let callbacks = prepare_threads(runtime, base, &image);
        if let Some(address) = runtime.memory().take_fault() {
            return Err(Error::message(format!(
                "DLL の表が正しくありません ({address:#x})"
            )));
        }
        let entry = (image.entry != 0).then(|| base + image.entry);
        let starts: Vec<u32> = pointers
            .into_iter()
            .chain(exports.values().copied())
            .chain(callbacks.iter().copied())
            .chain(entry)
            .collect();
        for section in image.sections.iter().filter(|section| section.has_code) {
            let start = base + section.address;
            let bytes = runtime
                .machine
                .memory
                .slice(start, section.size)
                .ok_or_else(invalid)?;
            let code = Code::prepare(start, bytes, &starts, cache.as_deref());
            runtime.machine.codes.push(code);
        }
        runtime.modules.push(Module {
            name: name.into(),
            range: base..base + image.size,
            exports,
        });
        Ok((base, callbacks, entry))
    });
    let (base, callbacks, entry) = prepared?;
    for callback in callbacks {
        call(callback, &[base, ATTACH, 0])?;
    }
    if let Some(entry) = entry
        && call(entry, &[base, ATTACH, 0])? as u32 == 0
    {
        return Err(Error::message("DLL の初期化に失敗しました"));
    }
    Ok(())
}
