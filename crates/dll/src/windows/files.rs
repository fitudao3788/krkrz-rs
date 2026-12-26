//! ファイルを直接使う関数。プラグインは本体のストレージを通して読むので、ここではないものとして答える。

use super::{FALSE, TRUE, fail};
use crate::runtime::{HostFunction, with};

const INVALID: u64 = 0xffff_ffff;
const NOT_FOUND: u32 = 2;
const BAD_HANDLE: u32 = 6;

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("GetStdHandle", |a| {
        a.long();
        Ok(0)
    }),
    ("SetStdHandle", |a| {
        let _ = (a.long(), a.long());
        Ok(TRUE)
    }),
    ("GetFileType", |a| {
        a.long();
        Ok(0)
    }),
    ("SetHandleCount", |a| Ok(a.long().into())),
    ("GetConsoleMode", |a| {
        let _ = (a.long(), a.long());
        fail(BAD_HANDLE, FALSE)
    }),
    ("CloseHandle", |a| {
        let handle = a.long();
        with(|runtime| runtime.threads.close(handle));
        Ok(TRUE)
    }),
    ("FlushFileBuffers", |a| {
        a.long();
        Ok(TRUE)
    }),
    ("WriteFile", |a| {
        let (_, _, size, written, _) = (a.long(), a.long(), a.long(), a.long(), a.long());
        if written != 0 {
            with(|runtime| runtime.memory().set_long(written, size));
        }
        Ok(TRUE)
    }),
    ("ReadFile", |a| {
        let _ = (a.long(), a.long(), a.long(), a.long(), a.long());
        fail(BAD_HANDLE, FALSE)
    }),
    ("WriteConsoleW", |a| {
        let _ = (a.long(), a.long(), a.long(), a.long(), a.long());
        fail(BAD_HANDLE, FALSE)
    }),
    ("SetFilePointer", |a| {
        let _ = (a.long(), a.long(), a.long(), a.long());
        fail(BAD_HANDLE, INVALID)
    }),
    ("SetFilePointerEx", |a| {
        let _ = (a.long(), a.quad(), a.long(), a.long());
        fail(BAD_HANDLE, FALSE)
    }),
    ("GetFileSize", |a| {
        let _ = (a.long(), a.long());
        fail(BAD_HANDLE, INVALID)
    }),
    ("CreateFileA", |a| {
        let _ = (
            a.long(),
            a.long(),
            a.long(),
            a.long(),
            a.long(),
            a.long(),
            a.long(),
        );
        fail(NOT_FOUND, INVALID)
    }),
    ("CreateFileW", |a| {
        let _ = (
            a.long(),
            a.long(),
            a.long(),
            a.long(),
            a.long(),
            a.long(),
            a.long(),
        );
        fail(NOT_FOUND, INVALID)
    }),
    ("GetFileAttributesA", |a| {
        a.long();
        fail(NOT_FOUND, INVALID)
    }),
    ("GetFileAttributesW", |a| {
        a.long();
        fail(NOT_FOUND, INVALID)
    }),
];
