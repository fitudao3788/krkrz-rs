//! スレッドと、その待ち合わせの関数。

use std::time::{Duration, Instant};

use krkrz_tjs2::Result;

use super::{FALSE, TRUE, fail};
use crate::runtime::{Arguments, HostFunction, Object, Wait, with};

const INFINITE: u32 = u32::MAX;
const WAIT_TIMEOUT: u64 = 258;
const BAD_HANDLE: u32 = 6;
const CREATE_SUSPENDED: u32 = 4;

fn deadline(milliseconds: u32) -> Option<Instant> {
    (milliseconds != INFINITE).then(|| Instant::now() + Duration::from_millis(milliseconds.into()))
}

/// `handles` がそろうまで待つ。そろわなければ、後で呼び直される。
fn wait_for(handles: Vec<u32>, is_all: bool, milliseconds: u32) -> Result<u64> {
    with(|runtime| {
        let scheduler = &mut runtime.threads;
        if let Some(index) = scheduler.acquire(&handles, is_all) {
            scheduler.stop_waiting();
            return Ok(index.into());
        }
        if milliseconds == 0 || scheduler.has_expired() {
            scheduler.stop_waiting();
            return Ok(WAIT_TIMEOUT);
        }
        runtime.block(Wait {
            handles,
            is_all,
            deadline: deadline(milliseconds),
            ..Wait::default()
        });
        Ok(0)
    })
}

fn wait_for_one(a: &mut Arguments) -> Result<u64> {
    let (handle, milliseconds) = (a.long(), a.long());
    wait_for(vec![handle], false, milliseconds)
}

fn wait_for_many(a: &mut Arguments) -> Result<u64> {
    let (count, handles, is_all, milliseconds) = (a.long(), a.long(), a.flag(), a.long());
    let handles = with(|runtime| {
        let count = count.min(64);
        (0..count)
            .map(|index| runtime.memory().long(handles + index * 4))
            .collect()
    });
    wait_for(handles, is_all, milliseconds)
}

fn sleep(milliseconds: u32) -> Result<u64> {
    /// 他のスレッドがないときに、実際に休む時間の上限。
    const LONGEST: u32 = 100;
    let is_alone = with(|runtime| !runtime.threads.has_workers());
    if is_alone {
        std::thread::sleep(Duration::from_millis(milliseconds.min(LONGEST).into()));
        return Ok(0);
    }
    with(|runtime| {
        if runtime.threads.has_expired() {
            runtime.threads.stop_waiting();
        } else {
            runtime.block(Wait {
                deadline: deadline(milliseconds),
                ..Wait::default()
            });
        }
    });
    Ok(0)
}

fn create(a: &mut Arguments) -> Result<u64> {
    let (_, _, start, parameter, flags, id) = (a.long(), a.long(), a.long(), a.long(), a.long(), a.long());
    Ok(with(|runtime| {
        let (handle, number) = runtime.create_thread(start, parameter, flags & CREATE_SUSPENDED != 0);
        if id != 0 {
            runtime.memory().set_long(id, number);
        }
        handle
    })
    .into())
}

fn add(object: Object) -> Result<u64> {
    Ok(with(|runtime| runtime.threads.add(object)).into())
}

fn create_event(a: &mut Arguments) -> Result<u64> {
    let (_, is_manual, is_signaled, _) = (a.long(), a.flag(), a.flag(), a.long());
    add(Object::Event {
        is_manual,
        is_signaled,
    })
}

fn create_mutex(a: &mut Arguments) -> Result<u64> {
    let (_, is_owned, _) = (a.long(), a.flag(), a.long());
    let handle = with(|runtime| {
        let handle = runtime.threads.add(Object::Mutex {
            owner: None,
            count: 0,
        });
        if is_owned {
            runtime.threads.acquire(&[handle], false);
        }
        handle
    });
    Ok(handle.into())
}

fn create_semaphore(a: &mut Arguments) -> Result<u64> {
    let (_, count, maximum, _) = (a.long(), a.long(), a.long(), a.long());
    add(Object::Semaphore { count, maximum })
}

fn signal_event(a: &mut Arguments, value: bool) -> Result<u64> {
    let handle = a.long();
    let found = with(|runtime| match runtime.threads.object(handle) {
        Some(Object::Event { is_signaled, .. }) => {
            *is_signaled = value;
            true
        }
        _ => false,
    });
    if found { Ok(TRUE) } else { fail(BAD_HANDLE, FALSE) }
}

fn release_semaphore(a: &mut Arguments) -> Result<u64> {
    let (handle, added, previous) = (a.long(), a.long(), a.long());
    let released = with(|runtime| {
        let Some(Object::Semaphore { count, maximum }) = runtime.threads.object(handle) else {
            return false;
        };
        let old = *count;
        let Some(new) = old.checked_add(added).filter(|new| new <= maximum) else {
            return false;
        };
        *count = new;
        if previous != 0 {
            runtime.memory().set_long(previous, old);
        }
        true
    });
    Ok(released.into())
}

fn suspend(a: &mut Arguments, is_suspended: bool) -> Result<u64> {
    let handle = a.long();
    let previous = with(|runtime| runtime.threads.suspend(handle, is_suspended));
    Ok(previous.unwrap_or(u32::MAX).into())
}

pub const FUNCTIONS: &[(&str, HostFunction)] = &[
    ("CreateThread", create),
    ("ExitThread", |a| {
        let code = a.long();
        with(|runtime| runtime.finish_thread(code));
        Ok(0)
    }),
    ("FreeLibraryAndExitThread", |a| {
        let (_, code) = (a.long(), a.long());
        with(|runtime| runtime.finish_thread(code));
        Ok(0)
    }),
    ("TerminateThread", |a| {
        let (handle, code) = (a.long(), a.long());
        Ok(with(|runtime| runtime.threads.terminate(handle, code)).into())
    }),
    ("GetExitCodeThread", |a| {
        let (handle, code) = (a.long(), a.long());
        Ok(with(|runtime| {
            let exit_code = runtime.threads.exit_code(handle);
            if let Some(exit_code) = exit_code {
                runtime.memory().set_long(code, exit_code);
            }
            exit_code.is_some()
        })
        .into())
    }),
    ("ResumeThread", |a| suspend(a, false)),
    ("SuspendThread", |a| suspend(a, true)),
    ("SetThreadPriority", |a| {
        let _ = (a.long(), a.long());
        Ok(TRUE)
    }),
    ("GetThreadPriority", |a| {
        a.long();
        Ok(0)
    }),
    ("SetThreadAffinityMask", |a| {
        let _ = (a.long(), a.long());
        Ok(1)
    }),
    ("GetCurrentThread", |_| Ok(0xffff_fffe)),
    ("GetCurrentThreadId", |_| {
        Ok(with(|runtime| runtime.threads.current_id()).into())
    }),
    ("Sleep", |a| sleep(a.long())),
    ("SleepEx", |a| {
        let (milliseconds, _) = (a.long(), a.long());
        sleep(milliseconds)
    }),
    ("SwitchToThread", |_| sleep(0)),
    ("WaitForSingleObject", wait_for_one),
    ("WaitForSingleObjectEx", |a| {
        let (handle, milliseconds, _) = (a.long(), a.long(), a.long());
        wait_for(vec![handle], false, milliseconds)
    }),
    ("WaitForMultipleObjects", wait_for_many),
    ("WaitForMultipleObjectsEx", |a| {
        let result = wait_for_many(a);
        a.long();
        result
    }),
    ("CreateEventA", create_event),
    ("CreateEventW", create_event),
    ("SetEvent", |a| signal_event(a, true)),
    ("ResetEvent", |a| signal_event(a, false)),
    ("CreateMutexA", create_mutex),
    ("CreateMutexW", create_mutex),
    ("ReleaseMutex", |a| {
        let handle = a.long();
        Ok(with(|runtime| runtime.threads.release_mutex(handle)).into())
    }),
    ("CreateSemaphoreA", create_semaphore),
    ("CreateSemaphoreW", create_semaphore),
    ("ReleaseSemaphore", release_semaphore),
    ("EnterCriticalSection", |a| {
        let address = a.long();
        with(|runtime| {
            if runtime.threads.enter_section(address) {
                runtime.threads.stop_waiting();
            } else {
                runtime.block(Wait {
                    section: Some(address),
                    ..Wait::default()
                });
            }
        });
        Ok(0)
    }),
    ("TryEnterCriticalSection", |a| {
        let address = a.long();
        Ok(with(|runtime| runtime.threads.enter_section(address)).into())
    }),
    ("LeaveCriticalSection", |a| {
        let address = a.long();
        with(|runtime| runtime.threads.leave_section(address));
        Ok(0)
    }),
    ("DeleteCriticalSection", |a| {
        let address = a.long();
        with(|runtime| runtime.threads.delete_section(address));
        Ok(0)
    }),
];
