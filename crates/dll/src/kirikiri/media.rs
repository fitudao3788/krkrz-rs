//! DLL が加える、ストレージの種類 (`iTVPStorageMedia`)。

use std::{cell::RefCell, collections::HashMap, io, rc::Rc};

use krkrz_core::{engine::engine, storage::Media};
use krkrz_tjs2::Result;

use super::value::{assign_text, text, write_text};
use crate::{
    runtime::{Arguments, HostFunction, call_virtual, state, with},
    windows::{read_stream, release_stream, retain_stream, write_stream},
};

// `iTVPStorageMedia` の関数の番号。
const ADD_REFERENCE: u32 = 0;
const RELEASE: u32 = 1;
const GET_NAME: u32 = 2;
const NORMALIZE_DOMAIN_NAME: u32 = 3;
const NORMALIZE_PATH_NAME: u32 = 4;
const CHECK_EXISTENT_STORAGE: u32 = 5;
const OPEN: u32 = 6;
const GET_LIST_AT: u32 = 7;

// `Open` に渡す、開き方。
const READ: u32 = 0;
const WRITE: u32 = 1;

/// 呼んでいる間だけ DLL に渡す `tTJSString`。
struct Text(u32);

impl Text {
    fn new(content: &str) -> Self {
        let address = with(|runtime| runtime.allocate(4));
        write_text(address, &content.encode_utf16().collect::<Vec<_>>());
        Self(address)
    }

    fn content(&self) -> String {
        text(self.0).to_string()
    }
}

impl Drop for Text {
    fn drop(&mut self) {
        assign_text(self.0, &[]);
        with(|runtime| runtime.release(self.0));
    }
}

struct LibraryMedia(u32);

fn io_error(error: krkrz_tjs2::Error) -> io::Error {
    io::Error::other(error.to_string())
}

impl LibraryMedia {
    fn changed(&self, function: u32, content: &str) -> Result<String> {
        let content = Text::new(content);
        call_virtual(self.0, function, &[content.0])?;
        Ok(content.content())
    }

    /// `場所/パス` を、DLL の決まりに合わせる。
    fn name(&self, name: &str) -> Result<Text> {
        let at = name.find('/').unwrap_or(name.len());
        let (domain, path) = name.split_at(at);
        let domain = self.changed(NORMALIZE_DOMAIN_NAME, domain)?;
        let path = self.changed(NORMALIZE_PATH_NAME, if path.is_empty() { "/" } else { path })?;
        Ok(Text::new(&format!("{domain}{path}")))
    }

    /// 開いた `IStream` を `operate` で使い、閉じる。
    fn with_stream<T>(&self, name: &str, mode: u32, operate: impl FnOnce(u32) -> Result<T>) -> io::Result<T> {
        let run = || {
            let name = self.name(name)?;
            Ok(call_virtual(self.0, OPEN, &[name.0, mode])? as u32)
        };
        let stream = run().map_err(io_error)?;
        if stream == 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("ストレージ {name} を開けません"),
            ));
        }
        let result = operate(stream);
        release_stream(stream).and(result).map_err(io_error)
    }

    fn log_failure<T: Default>(result: Result<T>) -> T {
        result.unwrap_or_else(|error| {
            engine().log(&format!("DLL のストレージを使えません: {error}"));
            T::default()
        })
    }
}

impl Media for LibraryMedia {
    fn exists(&self, name: &str) -> bool {
        let ask = || {
            let name = self.name(name)?;
            Ok(call_virtual(self.0, CHECK_EXISTENT_STORAGE, &[name.0])? & 0xff != 0)
        };
        Self::log_failure(ask())
    }

    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        self.with_stream(name, READ, read_stream)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.with_stream(name, WRITE, |stream| write_stream(stream, bytes))
    }

    fn list(&self, folder: &str) -> Vec<String> {
        let ask = || {
            let folder = self.name(folder)?;
            let lister = super::system::create_object("iTVPStorageLister", LISTER_METHODS);
            let result = call_virtual(self.0, GET_LIST_AT, &[folder.0, lister]);
            with(|runtime| runtime.release(lister));
            let names = state::<Lists>().0.borrow_mut().remove(&lister);
            result.map(|_| names.unwrap_or_default())
        };
        Self::log_failure(ask())
    }
}

/// DLL が挙げている途中の、ファイルの名前。
#[derive(Default)]
struct Lists(RefCell<HashMap<u32, Vec<String>>>);

const LISTER_METHODS: &[HostFunction] = &[
    // Add
    |a| {
        let (this, name) = (a.long(), text(a.long()).to_string());
        state::<Lists>()
            .0
            .borrow_mut()
            .entry(this)
            .or_default()
            .push(name);
        Ok(0)
    },
];

fn media_name(media: u32) -> Result<String> {
    LibraryMedia(media).changed(GET_NAME, "")
}

fn register(arguments: &mut Arguments) -> Result<u64> {
    let media = arguments.long();
    let name = media_name(media)?;
    call_virtual(media, ADD_REFERENCE, &[])?;
    engine()
        .storage
        .borrow_mut()
        .add_media(&name, Rc::new(LibraryMedia(media)));
    Ok(0)
}

fn unregister(arguments: &mut Arguments) -> Result<u64> {
    let media = arguments.long();
    let name = media_name(media)?;
    engine().storage.borrow_mut().remove_media(&name);
    call_virtual(media, RELEASE, &[])?;
    Ok(0)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("void ::TVPRegisterStorageMedia(iTVPStorageMedia *)", register),
    ("void ::TVPUnregisterStorageMedia(iTVPStorageMedia *)", unregister),
    (
        "tTJSBinaryStream * ::TVPCreateBinaryStreamAdapter(IStream *)",
        // 本体が読むときも `IStream` のまま使う。
        |a| {
            let stream = a.long();
            if stream != 0 {
                retain_stream(stream)?;
            }
            Ok(stream.into())
        },
    ),
];
