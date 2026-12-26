//! Windows のメモリを扱う関数の代わり。

use krkrz_tjs2::Result;

use super::{FALSE, TRUE};
use crate::runtime::{Arguments, Heap, HostFunction, with};

const HEAP: u64 = 0x100;
const ZERO: u32 = 8;

fn allocate(size: u32, is_zero: bool) -> u32 {
    with(|runtime| {
        if is_zero {
            runtime.allocate(size)
        } else {
            runtime
                .heap
                .allocate(&mut runtime.machine.memory, size)
                .unwrap_or(0)
        }
    })
}

/// 大きさを変える。`address` が 0 なら、新しく割り当てる。
pub fn reallocate(address: u32, size: u32) -> u32 {
    if address == 0 {
        return allocate(size, true);
    }
    let old = with(|runtime| Heap::size(&runtime.machine.memory, address));
    if size <= old && size >= old / 2 {
        return address;
    }
    let new = allocate(size, true);
    if new != 0 {
        with(|runtime| {
            runtime.memory().copy(address, new, old.min(size));
            runtime.release(address);
        });
    }
    new
}

fn free(arguments: &mut Arguments) -> Result<u64> {
    let address = arguments.long();
    with(|runtime| runtime.release(address));
    Ok(FALSE)
}

fn identity(arguments: &mut Arguments) -> Result<u64> {
    Ok(arguments.long().into())
}

/// ハンドルや戻り先を渡さず、読み書きできることだけを確かめる関数。0 なら使える。
fn is_bad(arguments: &mut Arguments) -> Result<u64> {
    let (address, size) = (arguments.long(), arguments.long());
    Ok(with(|runtime| runtime.memory().slice(address, size).is_none()).into())
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("GetProcessHeap", |_| Ok(HEAP)),
    ("HeapCreate", |a| {
        let _ = (a.long(), a.long(), a.long());
        Ok(HEAP)
    }),
    ("HeapDestroy", |a| {
        a.long();
        Ok(TRUE)
    }),
    ("HeapAlloc", |a| {
        let (_, flags, size) = (a.long(), a.long(), a.long());
        Ok(allocate(size, flags & ZERO != 0).into())
    }),
    ("HeapReAlloc", |a| {
        let (_, _, address, size) = (a.long(), a.long(), a.long(), a.long());
        Ok(reallocate(address, size).into())
    }),
    ("HeapFree", |a| {
        let (_, _, address) = (a.long(), a.long(), a.long());
        with(|runtime| runtime.release(address));
        Ok(TRUE)
    }),
    ("HeapSize", |a| {
        let (_, _, address) = (a.long(), a.long(), a.long());
        Ok(with(|runtime| Heap::size(runtime.memory(), address)).into())
    }),
    ("HeapSetInformation", |a| {
        let _ = (a.long(), a.long(), a.long(), a.long());
        Ok(TRUE)
    }),
    ("HeapValidate", |a| {
        let _ = (a.long(), a.long(), a.long());
        Ok(TRUE)
    }),
    ("VirtualAlloc", |a| {
        let (address, size, _, _) = (a.long(), a.long(), a.long(), a.long());
        if address != 0 {
            return Ok(address.into());
        }
        Ok(with(|runtime| Heap::pages(runtime.memory(), size).unwrap_or(0)).into())
    }),
    // ページは、少ししか使われないので戻さない。
    ("VirtualFree", |a| {
        let _ = (a.long(), a.long(), a.long());
        Ok(TRUE)
    }),
    ("VirtualProtect", |a| {
        let (_, _, _, old) = (a.long(), a.long(), a.long(), a.long());
        const READ_WRITE: u32 = 4;
        with(|runtime| runtime.memory().set_long(old, READ_WRITE));
        Ok(TRUE)
    }),
    ("GlobalAlloc", |a| {
        let (_, size) = (a.long(), a.long());
        Ok(allocate(size, true).into())
    }),
    ("GlobalFree", free),
    ("GlobalLock", identity),
    ("GlobalUnlock", |a| {
        a.long();
        Ok(TRUE)
    }),
    ("GlobalSize", |a| {
        let address = a.long();
        Ok(with(|runtime| Heap::size(runtime.memory(), address)).into())
    }),
    ("LocalAlloc", |a| {
        let (_, size) = (a.long(), a.long());
        Ok(allocate(size, true).into())
    }),
    ("LocalFree", free),
    ("CoTaskMemAlloc", |a| Ok(allocate(a.long(), true).into())),
    ("CoTaskMemFree", free),
    ("IsBadReadPtr", is_bad),
    ("IsBadWritePtr", is_bad),
    ("IsBadCodePtr", |a| {
        a.long();
        Ok(FALSE)
    }),
];
