//! 時刻や、動いている環境を調べる関数。

use std::{
    sync::OnceLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use krkrz_core::{engine::engine, text};
use krkrz_tjs2::{Error, Result};

use super::{FALSE, LastError, TRUE, fail};
use crate::runtime::{Arguments, HostFunction, state, with};

/// 読み込んだものとして扱う、Windows の DLL を表す値。
const SYSTEM_LIBRARY: u64 = 0x200;
const NOT_FOUND: u32 = 126;

fn running_time() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    // 0 を特別に扱うプログラムのために、少し進めておく。
    START.get_or_init(Instant::now).elapsed() + Duration::from_secs(60)
}

fn milliseconds(_: &mut Arguments) -> Result<u64> {
    Ok(running_time().as_millis() as u64)
}

/// 1601 年からの時間を、100 ナノ秒ごとに数えたもの。
fn write_time(address: u32) {
    const FROM_1601_TO_1970: u64 = 116_444_736_000_000_000;
    let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let time = time.as_nanos() as u64 / 100 + FROM_1601_TO_1970;
    with(|runtime| runtime.memory().write(address, time.to_le_bytes()));
}

fn read_text(address: u32, is_wide: bool) -> String {
    with(|runtime| {
        if is_wide {
            String::from_utf16_lossy(&runtime.memory().wide_text(address))
        } else {
            String::from_utf8_lossy(&runtime.memory().narrow_text(address)).into_owned()
        }
    })
}

/// DLL を表す値。名前がなければ、本体のプログラムを表す。
fn find_library(address: u32, is_wide: bool) -> Result<u64> {
    const PROGRAM: u64 = 0x40_0000;
    const SYSTEM: [&str; 4] = ["kernel32", "ntdll", "ole32", "user32"];
    if address == 0 {
        return Ok(PROGRAM);
    }
    let name = read_text(address, is_wide).to_lowercase().replace('\\', "/");
    let name = name.rsplit('/').next().unwrap_or_default();
    let name = name.strip_suffix(".dll").unwrap_or(name);
    if SYSTEM.contains(&name) {
        return Ok(SYSTEM_LIBRARY);
    }
    let known = with(|runtime| {
        let module = runtime.modules.iter().find(|module| module.name == name);
        module.map(|module| module.range.start)
    });
    known.map_or_else(|| fail(NOT_FOUND, 0), |base| Ok(base.into()))
}

/// 本体のプログラムか、読み込んだ DLL の場所。
fn module_path(handle: u32) -> String {
    let program = engine().executable_path();
    let name = with(|runtime| {
        let module = runtime.modules.iter().find(|module| module.range.start == handle);
        module.map(|module| module.name.clone())
    });
    name.map_or(program.clone(), |name| {
        let folder = program.rfind(['/', '\\']).map_or("", |end| &program[..=end]);
        format!("{folder}plugin\\{name}.dll")
    })
}

/// 入りきる分だけを写し、写した長さを返す。
fn write_wide(address: u32, capacity: u32, units: &[u16]) -> u64 {
    let length = units.len().min(capacity.saturating_sub(1) as usize);
    let bytes: Vec<u8> = units[..length]
        .iter()
        .chain(&[0])
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    if capacity > 0 {
        with(|runtime| runtime.memory().write_all(address, &bytes));
    }
    length as u64
}

fn write_narrow(address: u32, capacity: u32, content: &str) -> u64 {
    let mut bytes = text::encode_shift_jis(&content.encode_utf16().collect::<Vec<_>>());
    bytes.truncate(capacity.saturating_sub(1) as usize);
    let length = bytes.len() as u64;
    bytes.push(0);
    if capacity > 0 {
        with(|runtime| runtime.memory().write_all(address, &bytes));
    }
    length
}

/// 一度だけ作って使い続ける、固定の値。
fn constant(bytes: &[u8]) -> u64 {
    with(|runtime| {
        let address = runtime.allocate(bytes.len() as u32);
        runtime.memory().write_all(address, bytes);
        address.into()
    })
}

fn version(arguments: &mut Arguments) -> Result<u64> {
    let address = arguments.long();
    with(|runtime| {
        const NT: u32 = 2;
        for (index, value) in (1..).zip([MAJOR, MINOR, BUILD, NT]) {
            runtime.memory().set_long(address + index * 4, value);
        }
    });
    Ok(TRUE)
}

/// Windows 7 として答える。
const MAJOR: u32 = 6;
const MINOR: u32 = 1;
const BUILD: u32 = 7601;

fn stop(_: &mut Arguments) -> Result<u64> {
    Err(Error::message("DLL が異常終了しようとしました"))
}

fn zero_startup(arguments: &mut Arguments) -> Result<u64> {
    const SIZE: u32 = 68;
    let address = arguments.long();
    with(|runtime| {
        runtime.memory().write(address, [0; SIZE as usize]);
        runtime.memory().set_long(address, SIZE);
    });
    Ok(0)
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("GetLastError", |_| Ok(state::<LastError>().0.get().into())),
    ("SetLastError", |a| {
        state::<LastError>().0.set(a.long());
        Ok(0)
    }),
    ("GetTickCount", milliseconds),
    ("GetTickCount64", milliseconds),
    ("timeGetTime", milliseconds),
    ("QueryPerformanceCounter", |a| {
        let (address, time) = (a.long(), running_time().as_nanos() as u64);
        with(|runtime| runtime.memory().write(address, time.to_le_bytes()));
        Ok(TRUE)
    }),
    ("QueryPerformanceFrequency", |a| {
        let address = a.long();
        with(|runtime| runtime.memory().write(address, 1_000_000_000u64.to_le_bytes()));
        Ok(TRUE)
    }),
    ("GetSystemTimeAsFileTime", |a| {
        write_time(a.long());
        Ok(0)
    }),
    ("GetCurrentProcess", |_| Ok(0xffff_ffff)),
    ("GetCurrentProcessId", |_| Ok(0x1000)),
    ("ExitProcess", stop),
    ("TerminateProcess", stop),
    ("FatalAppExitA", stop),
    ("UnhandledExceptionFilter", |a| {
        a.long();
        Ok(0)
    }),
    ("SetUnhandledExceptionFilter", |a| {
        a.long();
        Ok(0)
    }),
    ("SetConsoleCtrlHandler", |a| {
        let _ = (a.long(), a.long());
        Ok(TRUE)
    }),
    ("IsDebuggerPresent", |_| Ok(FALSE)),
    ("OutputDebugStringA", |a| {
        engine().log(&read_text(a.long(), false));
        Ok(0)
    }),
    ("OutputDebugStringW", |a| {
        engine().log(&read_text(a.long(), true));
        Ok(0)
    }),
    ("IsProcessorFeaturePresent", |a| {
        // 比較と交換、MMX、SSE、時計、SSE2。
        Ok(matches!(a.long(), 2 | 3 | 6 | 8 | 10).into())
    }),
    ("GetVersion", |_| Ok((BUILD << 16 | MINOR << 8 | MAJOR).into())),
    ("GetVersionExA", version),
    ("GetVersionExW", version),
    // ポインターは隠さず、そのまま返す。
    ("EncodePointer", |a| Ok(a.long().into())),
    ("DecodePointer", |a| Ok(a.long().into())),
    ("GetModuleHandleA", |a| find_library(a.long(), false)),
    ("GetModuleHandleW", |a| find_library(a.long(), true)),
    ("GetModuleHandleExW", |a| {
        let (flags, name, target) = (a.long(), a.long(), a.long());
        const FROM_ADDRESS: u32 = 4;
        let handle = if flags & FROM_ADDRESS != 0 {
            with(|runtime| {
                let module = runtime.modules.iter().find(|module| module.range.contains(&name));
                module.map_or(0, |module| module.range.start.into())
            })
        } else {
            find_library(name, true)?
        };
        with(|runtime| runtime.memory().set_long(target, handle as u32));
        Ok((handle != 0).into())
    }),
    ("LoadLibraryA", |a| find_library(a.long(), false)),
    ("LoadLibraryW", |a| find_library(a.long(), true)),
    ("LoadLibraryExW", |a| {
        let (name, _, _) = (a.long(), a.long(), a.long());
        find_library(name, true)
    }),
    ("FreeLibrary", |a| {
        a.long();
        Ok(TRUE)
    }),
    ("DisableThreadLibraryCalls", |a| {
        a.long();
        Ok(TRUE)
    }),
    ("GetProcAddress", |a| {
        let (library, name) = (a.long(), a.long());
        let name = read_text(name, false);
        let found = with(|runtime| {
            let module = runtime
                .modules
                .iter()
                .find(|module| module.range.start == library);
            match module {
                Some(module) => module.export(&name),
                None => runtime.find_function(&name),
            }
        });
        const NO_FUNCTION: u32 = 127;
        found.map_or_else(|| fail(NO_FUNCTION, 0), |address| Ok(address.into()))
    }),
    ("GetModuleFileNameA", |a| {
        let (handle, address, capacity) = (a.long(), a.long(), a.long());
        Ok(write_narrow(address, capacity, &module_path(handle)))
    }),
    ("GetModuleFileNameW", |a| {
        let (handle, address, capacity) = (a.long(), a.long(), a.long());
        let path: Vec<u16> = module_path(handle).encode_utf16().collect();
        Ok(write_wide(address, capacity, &path))
    }),
    ("GetCommandLineA", |_| Ok(constant(b"krkrz.exe\0"))),
    ("GetCommandLineW", |_| Ok(constant(b"k\0r\0k\0r\0z\0\0\0"))),
    // 環境変数は、空のものを見せる。
    ("GetEnvironmentStrings", |_| Ok(constant(&[0; 4]))),
    ("GetEnvironmentStringsW", |_| Ok(constant(&[0; 4]))),
    ("FreeEnvironmentStringsA", |a| {
        a.long();
        Ok(TRUE)
    }),
    ("FreeEnvironmentStringsW", |a| {
        a.long();
        Ok(TRUE)
    }),
    ("GetEnvironmentVariableA", |a| {
        let _ = (a.long(), a.long(), a.long());
        fail(203, 0)
    }),
    ("GetEnvironmentVariableW", |a| {
        let _ = (a.long(), a.long(), a.long());
        fail(203, 0)
    }),
    ("GetStartupInfoA", zero_startup),
    ("GetStartupInfoW", zero_startup),
    ("GetSystemInfo", |a| {
        let address = a.long();
        with(|runtime| {
            let values = [0, 0x1000, 0x1_0000, 0x7ffe_ffff, 1, 1, 586, 0x1_0000, 0x0f00_0006];
            for (index, value) in (0..).zip(values) {
                runtime.memory().set_long(address + index * 4, value);
            }
        });
        Ok(0)
    }),
    ("GetTimeZoneInformation", |a| {
        let address = a.long();
        with(|runtime| runtime.memory().write(address, [0; 172]));
        const UNKNOWN: u64 = 0;
        Ok(UNKNOWN)
    }),
    ("CoCreateGuid", |a| {
        let address = a.long();
        let bytes: [u8; 16] = std::array::from_fn(|_| (krkrz_tjs2::random() * 256.0) as u8);
        with(|runtime| runtime.memory().write(address, bytes));
        Ok(0)
    }),
    ("CoInitialize", |a| {
        a.long();
        Ok(0)
    }),
    ("CoUninitialize", |_| Ok(0)),
    ("RtlCaptureStackBackTrace", |a| {
        let _ = (a.long(), a.long(), a.long(), a.long());
        Ok(0)
    }),
];
