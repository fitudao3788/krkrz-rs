//! ウィンドウへの通知。DLL から見えるウィンドウはないので、送れなかったことにする。

use krkrz_tjs2::Result;

use super::{FALSE, fail};
use crate::runtime::{Arguments, HostFunction};

fn post(arguments: &mut Arguments) -> Result<u64> {
    const INVALID_WINDOW: u32 = 1400;
    (0..4).for_each(|_| {
        arguments.long();
    });
    fail(INVALID_WINDOW, FALSE)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[("PostMessageA", post), ("PostMessageW", post)];
