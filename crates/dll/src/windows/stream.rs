//! ファイルの中身を読み書きする `IStream`。中身は、すべてメモリーに置く。

use std::{cell::RefCell, collections::HashMap};

use krkrz_core::engine::engine;
use krkrz_tjs2::{Error, Result};

use crate::runtime::{Arguments, Cleanup, HostFunction, call_virtual, state, with};

const OK: u64 = 0;
const NOT_SUPPORTED: u64 = 0x8000_4002;
const NOT_IMPLEMENTED: u64 = 0x8000_4001;
const INVALID: u64 = 0x8003_0001;

struct Stream {
    bytes: Vec<u8>,
    position: u64,
    references: u32,
    /// 書き込んだ後、閉じるときに保存する名前。
    saves_to: Option<String>,
}

#[derive(Default)]
struct Streams {
    table: RefCell<u32>,
    open: RefCell<HashMap<u32, Stream>>,
}

/// 参照が 1 つある `IStream` を作る。
pub fn create(bytes: Vec<u8>, saves_to: Option<String>) -> u32 {
    let streams = state::<Streams>();
    let mut table = streams.table.borrow_mut();
    let object = with(|runtime| {
        if *table == 0 {
            *table = runtime.table("IStream", Cleanup::Function, METHODS);
        }
        let object = runtime.allocate(4);
        runtime.memory().set_long(object, *table);
        object
    });
    let stream = Stream {
        bytes,
        position: 0,
        references: 1,
        saves_to,
    };
    streams.open.borrow_mut().insert(object, stream);
    object
}

fn with_stream(object: u32, operation: impl FnOnce(&mut Stream) -> u64) -> Result<u64> {
    let streams = state::<Streams>();
    let mut open = streams.open.borrow_mut();
    Ok(open.get_mut(&object).map_or(INVALID, operation))
}

fn write_long(address: u32, value: u32) {
    if address != 0 {
        with(|runtime| runtime.memory().set_long(address, value));
    }
}

fn write_quad(address: u32, value: u64) {
    if address != 0 {
        with(|runtime| runtime.memory().write(address, value.to_le_bytes()));
    }
}

fn release(arguments: &mut Arguments) -> Result<u64> {
    let object = arguments.long();
    let streams = state::<Streams>();
    let mut open = streams.open.borrow_mut();
    let Some(stream) = open.get_mut(&object) else {
        return Ok(0);
    };
    stream.references -= 1;
    if stream.references > 0 {
        return Ok(stream.references.into());
    }
    let stream = open.remove(&object);
    with(|runtime| runtime.release(object));
    if let Some(Stream {
        bytes,
        saves_to: Some(name),
        ..
    }) = stream
    {
        engine().storage.borrow_mut().write(&name, &bytes)?;
    }
    Ok(0)
}

fn unsupported_pair(arguments: &mut Arguments) -> Result<u64> {
    let _ = (
        arguments.long(),
        arguments.quad(),
        arguments.quad(),
        arguments.long(),
    );
    Ok(NOT_IMPLEMENTED)
}

const METHODS: &[HostFunction] = &[
    // QueryInterface。IUnknown、ISequentialStream、IStream だけを認める。
    |a| {
        let (object, kind, target) = (a.long(), a.long(), a.long());
        let kind = with(|runtime| runtime.memory().long(kind));
        if !matches!(kind, 0 | 0xc | 0x0c73_3a30) {
            write_long(target, 0);
            return Ok(NOT_SUPPORTED);
        }
        write_long(target, object);
        with_stream(object, |stream| {
            stream.references += 1;
            OK
        })
    },
    // AddRef
    |a| {
        with_stream(a.long(), |stream| {
            stream.references += 1;
            stream.references.into()
        })
    },
    release,
    // Read
    |a| {
        let (object, target, size, count) = (a.long(), a.long(), a.long(), a.long());
        with_stream(object, |stream| {
            let start = (stream.position as usize).min(stream.bytes.len());
            let end = start.saturating_add(size as usize).min(stream.bytes.len());
            with(|runtime| runtime.memory().write_all(target, &stream.bytes[start..end]));
            stream.position = end as u64;
            let read = (end - start) as u32;
            write_long(count, read);
            // 原作と同じく、終わりに届いて足りないときも成功とする。
            OK
        })
    },
    // Write
    |a| {
        let (object, source, size, count) = (a.long(), a.long(), a.long(), a.long());
        with_stream(object, |stream| {
            let start = stream.position as usize;
            let end = start + size as usize;
            if stream.bytes.len() < end {
                stream.bytes.resize(end, 0);
            }
            with(|runtime| {
                let bytes = runtime.memory().slice(source, size);
                stream.bytes[start..end].copy_from_slice(bytes.unwrap_or(&vec![0; size as usize]));
            });
            stream.position = end as u64;
            write_long(count, size);
            OK
        })
    },
    // Seek
    |a| {
        let (object, distance, origin, target) = (a.long(), a.quad() as i64, a.long(), a.long());
        with_stream(object, |stream| {
            let base = match origin {
                0 => 0,
                1 => stream.position,
                _ => stream.bytes.len() as u64,
            };
            let Some(position) = base.checked_add_signed(distance) else {
                return INVALID;
            };
            stream.position = position;
            write_quad(target, position);
            OK
        })
    },
    // SetSize
    |a| {
        let (object, size) = (a.long(), a.quad());
        const LARGEST: u64 = 0x4000_0000;
        with_stream(object, |stream| {
            if size > LARGEST {
                return INVALID;
            }
            stream.bytes.resize(size as usize, 0);
            OK
        })
    },
    // CopyTo
    |a| {
        let _ = (a.long(), a.long(), a.quad(), a.long(), a.long());
        Ok(NOT_IMPLEMENTED)
    },
    // Commit
    |a| {
        let _ = (a.long(), a.long());
        Ok(OK)
    },
    // Revert
    |a| {
        a.long();
        Ok(NOT_IMPLEMENTED)
    },
    unsupported_pair,
    unsupported_pair,
    // Stat
    |a| {
        const SIZE: usize = 72;
        const STREAM: u32 = 2;
        let (object, target, _) = (a.long(), a.long(), a.long());
        with_stream(object, |stream| {
            with(|runtime| runtime.memory().write(target, [0; SIZE]));
            write_long(target + 4, STREAM);
            write_quad(target + 8, stream.bytes.len() as u64);
            OK
        })
    },
    // Clone
    |a| {
        let (object, target) = (a.long(), a.long());
        let streams = state::<Streams>();
        let open = streams.open.borrow();
        let copied = open
            .get(&object)
            .map(|stream| (stream.bytes.clone(), stream.position));
        drop(open);
        let Some((bytes, position)) = copied else {
            return Ok(INVALID);
        };
        let new = create(bytes, None);
        write_long(target, new);
        with_stream(new, |stream| {
            stream.position = position;
            OK
        })
    },
];

pub const FUNCTIONS: &[(&str, HostFunction)] = &[("CreateStreamOnHGlobal", |a| {
    let (memory, _, target) = (a.long(), a.long(), a.long());
    let bytes = with(|runtime| {
        if memory == 0 {
            return Vec::new();
        }
        let size = crate::runtime::Heap::size(runtime.memory(), memory);
        runtime.memory().slice(memory, size).unwrap_or_default().to_vec()
    });
    let stream = create(bytes, None);
    write_long(target, stream);
    Ok(OK)
})];

// ここから下は、DLL が作ったものも含めて、`IStream` を本体から使うための関数。

const ADD_REFERENCE: u32 = 1;
const RELEASE: u32 = 2;
const READ: u32 = 3;
const WRITE: u32 = 4;
/// 1 度に読み書きする大きさ。
const PART: u32 = 1 << 18;

pub fn retain(stream: u32) -> Result<()> {
    call_virtual(stream, ADD_REFERENCE, &[]).map(|_| ())
}

pub fn release_reference(stream: u32) -> Result<()> {
    call_virtual(stream, RELEASE, &[]).map(|_| ())
}

/// `create` で作ったストリームの中身の全体。
pub fn content(stream: u32) -> Vec<u8> {
    let streams = state::<Streams>();
    let open = streams.open.borrow();
    open.get(&stream)
        .map(|stream| stream.bytes.clone())
        .unwrap_or_default()
}

/// 後ろに処理した大きさを書き込む場所が続く、作業用のメモリーを渡す。
fn with_part<T>(operate: impl FnOnce(u32, u32) -> Result<T>) -> Result<T> {
    let part = with(|runtime| runtime.allocate(PART + 4));
    let result = operate(part, part + PART);
    with(|runtime| runtime.release(part));
    result
}

/// 今の位置から、終わりまでを読む。
pub fn read_to_end(stream: u32) -> Result<Vec<u8>> {
    with_part(|part, count| {
        let mut bytes = Vec::new();
        loop {
            write_long(count, 0);
            let answer = call_virtual(stream, READ, &[part, PART, count])? as i32;
            let size = with(|runtime| runtime.memory().long(count)).min(PART);
            if answer < 0 {
                return Err(Error::message("DLL のストレージから読み込めません"));
            }
            if size == 0 {
                return Ok(bytes);
            }
            with(|runtime| bytes.extend_from_slice(runtime.memory().slice(part, size).unwrap_or_default()));
        }
    })
}

pub fn write_all(stream: u32, bytes: &[u8]) -> Result<()> {
    with_part(|part, count| {
        for chunk in bytes.chunks(PART as usize) {
            with(|runtime| runtime.memory().write_all(part, chunk));
            let answer = call_virtual(stream, WRITE, &[part, chunk.len() as u32, count])? as i32;
            if answer < 0 || with(|runtime| runtime.memory().long(count)) != chunk.len() as u32 {
                return Err(Error::message("DLL のストレージに書き込めません"));
            }
        }
        Ok(())
    })
}
