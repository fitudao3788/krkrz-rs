//! DLL のスレッド。解釈は 1 つのスレッドで行い、待つときと一定の量を実行するたびに切り替える。

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use krkrz_tjs2::{Error, Result};

use super::{PROCESS_POINTER, Runtime, THREAD_EXIT, THREAD_STORAGE, THREAD_STORAGE_POINTER};
use crate::{
    code::{EAX, ESP},
    machine::Registers,
};

/// 続けて実行するブロックの数。
const SLICE: u32 = 20_000;
/// 呼び出しが終わった後で、他のスレッドを先に進める時間の上限。
const BACKGROUND_TIME: Duration = Duration::from_millis(20);
const STACK_SIZE: u32 = 0x4_0000;
const THREAD_AREA_SIZE: u32 = 0x1000;
const FIRST_HANDLE: u32 = 0x0007_0000;
const FIRST_ID: u32 = 0x1004;
/// 終わっていないスレッドの終了コード。
pub const STILL_ACTIVE: u32 = 259;

/// 待っている内容。何もなければ、次の順番ですぐに進める。
#[derive(Default)]
pub struct Wait {
    pub handles: Vec<u32>,
    pub is_all: bool,
    /// 空くのを待つクリティカルセクション。
    pub section: Option<u32>,
    pub deadline: Option<Instant>,
    /// 呼び出しから戻る前に、他のスレッドへ譲っている。
    pub is_background: bool,
}

pub enum Object {
    Event { is_manual: bool, is_signaled: bool },
    Mutex { owner: Option<usize>, count: u32 },
    Semaphore { count: u32, maximum: u32 },
    Thread(usize),
}

#[derive(Default)]
struct Thread {
    /// 実行していない間の状態。
    registers: Registers,
    wait: Option<Wait>,
    exit_code: Option<u32>,
    suspended: u32,
}

/// DLL の持つ、スレッドごとの変数の初期値。
pub struct LocalTemplate {
    pub number: u32,
    pub first: u32,
    pub size: u32,
    pub zeros: u32,
}

pub struct Scheduler {
    /// 最初のものは、DLL を呼び出すスレッド。
    threads: Vec<Thread>,
    current: usize,
    /// DLL の呼び出しを実行しているスレッド。内側の呼び出しほど後ろ。
    frames: Vec<usize>,
    objects: HashMap<u32, Object>,
    last_handle: u32,
    /// クリティカルセクションの持ち主と、入った回数。
    sections: HashMap<u32, (usize, u32)>,
    pub templates: Vec<LocalTemplate>,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self {
            threads: vec![Thread::default()],
            current: 0,
            frames: Vec::new(),
            objects: HashMap::new(),
            last_handle: FIRST_HANDLE,
            sections: HashMap::new(),
            templates: Vec::new(),
        }
    }
}

impl Scheduler {
    pub fn current_id(&self) -> u32 {
        FIRST_ID + self.current as u32 * 4
    }

    pub fn has_workers(&self) -> bool {
        self.threads[1..].iter().any(|thread| thread.exit_code.is_none())
    }

    pub fn add(&mut self, object: Object) -> u32 {
        self.last_handle += 4;
        self.objects.insert(self.last_handle, object);
        self.last_handle
    }

    pub fn object(&mut self, handle: u32) -> Option<&mut Object> {
        self.objects.get_mut(&handle)
    }

    pub fn close(&mut self, handle: u32) {
        self.objects.remove(&handle);
    }

    fn thread_of(&self, handle: u32) -> Option<usize> {
        match handle {
            // 自分を指す、決まった値。
            0xffff_fffe => Some(self.current),
            _ => match self.objects.get(&handle) {
                Some(Object::Thread(index)) => Some(*index),
                _ => None,
            },
        }
    }

    pub fn exit_code(&self, handle: u32) -> Option<u32> {
        let thread = &self.threads[self.thread_of(handle)?];
        Some(thread.exit_code.unwrap_or(STILL_ACTIVE))
    }

    /// 前の停止の数を返す。
    pub fn suspend(&mut self, handle: u32, is_suspended: bool) -> Option<u32> {
        let index = self.thread_of(handle)?;
        let count = &mut self.threads[index].suspended;
        let previous = *count;
        *count = if is_suspended {
            previous + 1
        } else {
            previous.saturating_sub(1)
        };
        Some(previous)
    }

    pub fn terminate(&mut self, handle: u32, code: u32) -> bool {
        let Some(index) = self.thread_of(handle) else {
            return false;
        };
        self.finish(index, code);
        true
    }

    fn finish(&mut self, index: usize, code: u32) {
        self.threads[index].exit_code.get_or_insert(code);
        self.threads[index].wait = None;
        // 持ったままのものは、手放す。
        self.sections.retain(|_, (owner, _)| *owner != index);
    }

    pub fn is_finished(&self) -> bool {
        self.threads[self.current].exit_code.is_some()
    }

    pub fn enter_section(&mut self, address: u32) -> bool {
        let entry = self.sections.entry(address).or_insert((self.current, 0));
        let is_mine = entry.0 == self.current;
        entry.1 += u32::from(is_mine);
        is_mine
    }

    pub fn leave_section(&mut self, address: u32) {
        if let Some((_, count)) = self.sections.get_mut(&address) {
            *count -= 1;
            if *count == 0 {
                self.sections.remove(&address);
            }
        }
    }

    pub fn delete_section(&mut self, address: u32) {
        self.sections.remove(&address);
    }

    fn is_signaled(&self, handle: u32, waiter: usize) -> bool {
        match self.objects.get(&handle) {
            Some(Object::Event { is_signaled, .. }) => *is_signaled,
            Some(Object::Mutex { owner, .. }) => owner.is_none_or(|owner| owner == waiter),
            Some(Object::Semaphore { count, .. }) => *count > 0,
            Some(Object::Thread(index)) => self.threads[*index].exit_code.is_some(),
            // ないものは、待たない。
            None => true,
        }
    }

    /// 待っているものがそろっていれば受け取り、その番号を返す。
    pub fn acquire(&mut self, handles: &[u32], is_all: bool) -> Option<u32> {
        let waiter = self.current;
        let mut signaled = handles.iter().map(|handle| self.is_signaled(*handle, waiter));
        let first = if is_all {
            signaled.all(|is_signaled| is_signaled).then_some(0)?
        } else {
            signaled.position(|is_signaled| is_signaled)?
        };
        let taken = if is_all { handles } else { &handles[first..=first] };
        for handle in taken {
            match self.objects.get_mut(handle) {
                Some(Object::Event {
                    is_manual: false,
                    is_signaled,
                }) => *is_signaled = false,
                Some(Object::Mutex { owner, count }) => {
                    *owner = Some(waiter);
                    *count += 1;
                }
                Some(Object::Semaphore { count, .. }) => *count -= 1,
                _ => {}
            }
        }
        Some(first as u32)
    }

    pub fn release_mutex(&mut self, handle: u32) -> bool {
        let current = self.current;
        match self.objects.get_mut(&handle) {
            Some(Object::Mutex { owner, count }) if *owner == Some(current) => {
                *count -= 1;
                if *count == 0 {
                    *owner = None;
                }
                true
            }
            _ => false,
        }
    }

    /// 待っている内容を残す。同じ待ちを調べ直すときは、前の期限を使う。
    pub fn wait(&mut self, mut wait: Wait) {
        let previous = self.threads[self.current].wait.take();
        wait.deadline = previous.and_then(|previous| previous.deadline).or(wait.deadline);
        self.threads[self.current].wait = Some(wait);
    }

    pub fn has_expired(&self) -> bool {
        let wait = self.threads[self.current].wait.as_ref();
        wait.and_then(|wait| wait.deadline)
            .is_some_and(|deadline| Instant::now() >= deadline)
    }

    pub fn stop_waiting(&mut self) {
        self.threads[self.current].wait = None;
    }

    /// 内側の呼び出しを実行している間、外側のスレッドには切り替えられない。
    fn is_free(&self, index: usize) -> bool {
        let thread = &self.threads[index];
        thread.exit_code.is_none()
            && thread.suspended == 0
            && (!self.frames.contains(&index) || self.frames.last() == Some(&index))
    }

    fn is_ready(&self, index: usize) -> bool {
        let Some(wait) = &self.threads[index].wait else {
            return true;
        };
        if wait.is_background || wait.deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return true;
        }
        if let Some(section) = wait.section {
            return self
                .sections
                .get(&section)
                .is_none_or(|(owner, _)| *owner == index);
        }
        if wait.handles.is_empty() {
            return false;
        }
        let mut signaled = wait.handles.iter().map(|handle| self.is_signaled(*handle, index));
        if wait.is_all {
            signaled.all(|is_signaled| is_signaled)
        } else {
            signaled.any(|is_signaled| is_signaled)
        }
    }

    /// 次に進めるスレッド。譲っているスレッドは、他に進められるものがないときに選ぶ。
    fn next_ready(&self) -> Option<usize> {
        let count = self.threads.len();
        let order = (1..=count).map(|offset| (self.current + offset) % count);
        let ready = order.filter(|index| self.is_free(*index) && self.is_ready(*index));
        let is_background = |index: &usize| {
            let wait = self.threads[*index].wait.as_ref();
            wait.is_some_and(|wait| wait.is_background)
        };
        let mut ready: Vec<usize> = ready.collect();
        ready.sort_by_key(|index| {
            let expired = self.threads[*index].wait.as_ref().and_then(|wait| wait.deadline);
            is_background(index) && expired.is_none_or(|deadline| Instant::now() < deadline)
        });
        ready.first().copied()
    }

    fn earliest_deadline(&self) -> Option<Instant> {
        let waiting = (0..self.threads.len()).filter(|index| self.is_free(*index));
        waiting
            .filter_map(|index| self.threads[index].wait.as_ref()?.deadline)
            .min()
    }
}

impl Runtime {
    fn switch_to(&mut self, next: usize) {
        let scheduler = &mut self.threads;
        if next != scheduler.current {
            scheduler.threads[scheduler.current].registers = self.machine.registers;
            self.machine.registers = scheduler.threads[next].registers;
            scheduler.current = next;
        }
        self.machine.budget = if scheduler.has_workers() { SLICE } else { u32::MAX };
    }

    /// 進められるスレッドに切り替える。どれも期限を待つだけなら、その時まで休む。
    pub fn schedule(&mut self) -> Result<()> {
        loop {
            if let Some(next) = self.threads.next_ready() {
                self.switch_to(next);
                return Ok(());
            }
            let Some(deadline) = self.threads.earliest_deadline() else {
                return Err(Error::message("DLL のスレッドが、互いを待ったままになりました"));
            };
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
    }

    /// DLL の呼び出しを始める。
    pub fn enter_frame(&mut self) {
        self.threads.frames.push(self.threads.current);
    }

    /// DLL の呼び出しを終える。失敗して別のスレッドにいれば、そのスレッドは終わらせる。
    pub fn leave_frame(&mut self) {
        let Some(owner) = self.threads.frames.pop() else {
            return;
        };
        let current = self.threads.current;
        if current != owner {
            self.threads.finish(current, u32::MAX);
            self.switch_to(owner);
        }
        self.threads.stop_waiting();
    }

    /// 呼び出しから戻れるか。戻る前に、進められる他のスレッドがあれば先に進める。
    pub fn can_return(&mut self) -> bool {
        let scheduler = &mut self.threads;
        let current = scheduler.current;
        if scheduler.frames.last() != Some(&current) {
            return false;
        }
        let was_background = scheduler.threads[current]
            .wait
            .take()
            .is_some_and(|wait| wait.is_background);
        if was_background || scheduler.frames.len() > 1 || !scheduler.has_workers() {
            return true;
        }
        scheduler.threads[current].wait = Some(Wait {
            deadline: Some(Instant::now() + BACKGROUND_TIME),
            is_background: true,
            ..Wait::default()
        });
        false
    }

    pub fn finish_thread(&mut self, code: u32) {
        self.threads.finish(self.threads.current, code);
    }

    /// `start(parameter)` を実行するスレッドを作り、そのハンドルと番号を返す。
    pub fn create_thread(&mut self, start: u32, parameter: u32, is_suspended: bool) -> (u32, u32) {
        let stack = self.memory().grow(STACK_SIZE);
        let area = self.memory().grow(THREAD_AREA_SIZE);
        let storage = area + THREAD_STORAGE;
        let main = self.threads.threads[0].registers.thread_area;
        let main = if self.threads.current == 0 {
            self.machine.registers.thread_area
        } else {
            main
        };
        let process = self.memory().long(main + PROCESS_POINTER);
        let values = [
            (0, u32::MAX),
            (4, stack + STACK_SIZE),
            (8, stack),
            (0x18, area),
            (THREAD_STORAGE_POINTER, storage),
            (PROCESS_POINTER, process),
        ];
        for (offset, value) in values {
            self.memory().set_long(area + offset, value);
        }
        for index in 0..self.threads.templates.len() {
            let template = &self.threads.templates[index];
            let (number, first, size, zeros) =
                (template.number, template.first, template.size, template.zeros);
            let block = self.allocate((size + zeros).max(4));
            self.memory().copy(first, block, size);
            self.memory().set_long(storage + number * 4, block);
        }
        let top = stack + STACK_SIZE - 64;
        self.memory().set_long(top, parameter);
        self.memory().set_long(top - 4, THREAD_EXIT);
        let mut registers = Registers::default();
        registers.general[usize::from(ESP)] = top - 4;
        registers.general[usize::from(EAX)] = 0;
        registers.thread_area = area;
        registers.next = start;
        let index = self.threads.threads.len();
        self.threads.threads.push(Thread {
            registers,
            suspended: u32::from(is_suspended),
            ..Thread::default()
        });
        self.machine.budget = SLICE;
        let handle = self.threads.add(Object::Thread(index));
        (handle, FIRST_ID + index as u32 * 4)
    }
}
