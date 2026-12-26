//! Rust の読み込み元を、COM の `IStream` に見せる。

use std::{
    ffi::c_void,
    io::{Read, Seek, SeekFrom},
    sync::{Mutex, MutexGuard, PoisonError},
};

use windows::Win32::{
    Foundation::{E_NOTIMPL, S_FALSE, S_OK, STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION, STG_E_READFAULT},
    System::Com::{
        ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC, STGTY_STREAM,
        STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_END, STREAM_SEEK_SET,
    },
};
use windows_core::{HRESULT, Ref, Result, implement};

use crate::shared::SharedReader;

#[implement(IStream)]
pub struct Stream(Mutex<SharedReader>);

impl Stream {
    pub fn create(source: &SharedReader) -> IStream {
        Self(Mutex::new(source.clone())).into()
    }

    fn source(&self) -> MutexGuard<'_, SharedReader> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn read(&self, mut output: &mut [u8]) -> std::io::Result<usize> {
        let mut source = self.source();
        let mut total = 0;
        while !output.is_empty() {
            let count = source.read(output)?;
            if count == 0 {
                break;
            }
            output = &mut output[count..];
            total += count;
        }
        Ok(total)
    }
}

impl ISequentialStream_Impl for Stream_Impl {
    fn Read(&self, buffer: *mut c_void, size: u32, read: *mut u32) -> HRESULT {
        // SAFETY: 呼び出し側が、`size` バイトを書ける領域を渡す。
        let output = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<u8>(), size as usize) };
        let Ok(count) = self.read(output) else {
            return STG_E_READFAULT;
        };
        if !read.is_null() {
            // SAFETY: null でなければ、書き込める場所を指している。
            unsafe { *read = count as u32 };
        }
        if count < size as usize { S_FALSE } else { S_OK }
    }

    fn Write(&self, _buffer: *const c_void, _size: u32, _written: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for Stream_Impl {
    fn Seek(&self, distance: i64, origin: STREAM_SEEK, new_position: *mut u64) -> Result<()> {
        let target = match origin {
            STREAM_SEEK_SET => SeekFrom::Start(distance as u64),
            STREAM_SEEK_CUR => SeekFrom::Current(distance),
            STREAM_SEEK_END => SeekFrom::End(distance),
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        let position = self.source().seek(target).map_err(|_| STG_E_INVALIDFUNCTION)?;
        if !new_position.is_null() {
            // SAFETY: null でなければ、書き込める場所を指している。
            unsafe { *new_position = position };
        }
        Ok(())
    }

    fn SetSize(&self, _size: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(&self, _target: Ref<IStream>, _size: u64, _read: *mut u64, _written: *mut u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _flags: &STGC) -> Result<()> {
        Ok(())
    }

    fn Revert(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn LockRegion(&self, _offset: u64, _size: u64, _kind: &LOCKTYPE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn UnlockRegion(&self, _offset: u64, _size: u64, _kind: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Stat(&self, status: *mut STATSTG, _flag: &STATFLAG) -> Result<()> {
        // SAFETY: 呼び出し側が、書き込める場所を渡す。
        unsafe {
            status.write(STATSTG {
                r#type: STGTY_STREAM.0 as u32,
                cbSize: self.source().size(),
                ..Default::default()
            })
        };
        Ok(())
    }

    fn Clone(&self) -> Result<IStream> {
        Ok(Stream::create(&self.source()))
    }
}
