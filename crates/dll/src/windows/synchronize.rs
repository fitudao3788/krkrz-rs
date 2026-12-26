//! スレッドごとの変数と、分けられない読み書き。

use std::cell::Cell;

use krkrz_tjs2::Result;

use super::{FALSE, TRUE};
use crate::runtime::{Arguments, HostFunction, with};

/// スレッドごとの変数の数。領域の、`THREAD_STORAGE` とは別の場所に置く。
const SLOT_COUNT: u32 = 128;
const SLOTS: u32 = 0xc00;
const NO_SLOT: u64 = 0xffff_ffff;

#[derive(Default)]
struct UsedSlots(Cell<u32>);

fn slot(number: u32) -> u32 {
    with(|runtime| runtime.machine.registers.thread_area) + SLOTS + number * 4
}

fn allocate_slot(_: &mut Arguments) -> Result<u64> {
    let used = crate::runtime::state::<UsedSlots>();
    let number = used.0.get();
    if number >= SLOT_COUNT {
        return Ok(NO_SLOT);
    }
    used.0.set(number + 1);
    Ok(number.into())
}

fn read_slot(arguments: &mut Arguments) -> Result<u64> {
    let number = arguments.long();
    if number >= SLOT_COUNT {
        return Ok(0);
    }
    let address = slot(number);
    super::fail(0, with(|runtime| runtime.memory().long(address)).into())
}

fn write_slot(arguments: &mut Arguments) -> Result<u64> {
    let (number, value) = (arguments.long(), arguments.long());
    if number >= SLOT_COUNT {
        return Ok(FALSE);
    }
    let address = slot(number);
    with(|runtime| runtime.memory().set_long(address, value));
    Ok(TRUE)
}

fn ignore_one(arguments: &mut Arguments) -> Result<u64> {
    arguments.long();
    Ok(TRUE)
}

fn ignore_two(arguments: &mut Arguments) -> Result<u64> {
    let _ = (arguments.long(), arguments.long());
    Ok(TRUE)
}

fn add(address: u32, distance: u32) -> u32 {
    with(|runtime| {
        let value = runtime.memory().long(address);
        runtime.memory().set_long(address, value.wrapping_add(distance));
        value
    })
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("TlsAlloc", allocate_slot),
    ("TlsGetValue", read_slot),
    ("TlsSetValue", write_slot),
    ("TlsFree", ignore_one),
    ("FlsAlloc", |a| {
        a.long();
        allocate_slot(a)
    }),
    ("FlsGetValue", read_slot),
    ("FlsSetValue", write_slot),
    ("FlsFree", ignore_one),
    ("InitializeCriticalSection", ignore_one),
    ("InitializeCriticalSectionAndSpinCount", ignore_two),
    ("InitializeCriticalSectionEx", |a| {
        a.long();
        ignore_two(a)
    }),
    ("InterlockedIncrement", |a| {
        Ok(add(a.long(), 1).wrapping_add(1).into())
    }),
    ("InterlockedDecrement", |a| {
        Ok(add(a.long(), u32::MAX).wrapping_sub(1).into())
    }),
    ("InterlockedExchangeAdd", |a| {
        let (address, value) = (a.long(), a.long());
        Ok(add(address, value).into())
    }),
    ("InterlockedExchange", |a| {
        let (address, value) = (a.long(), a.long());
        Ok(with(|runtime| {
            let old = runtime.memory().long(address);
            runtime.memory().set_long(address, value);
            old
        })
        .into())
    }),
    ("InterlockedCompareExchange", |a| {
        let (address, value, expected) = (a.long(), a.long(), a.long());
        Ok(with(|runtime| {
            let old = runtime.memory().long(address);
            if old == expected {
                runtime.memory().set_long(address, value);
            }
            old
        })
        .into())
    }),
    ("InitializeSListHead", |a| {
        let address = a.long();
        with(|runtime| runtime.memory().write(address, [0; 8]));
        Ok(0)
    }),
];
