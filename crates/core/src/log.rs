//! 動作の記録。

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::{self, Write},
    path::Path,
};

const KEPT_LINES: usize = 2048;
const UTF16_MARK: [u8; 2] = [0xff, 0xfe];

pub struct Log {
    /// 時刻を付けた、最近の行。
    lines: RefCell<VecDeque<String>>,
    /// 最近の行から消えても、ファイルには残す行。
    important: RefCell<Vec<String>>,
    file: RefCell<Option<File>>,
    pub location: RefCell<Option<String>>,
    pub starts_on_error: Cell<bool>,
    pub clears_on_error: Cell<bool>,
}

impl Default for Log {
    fn default() -> Self {
        Self {
            lines: RefCell::default(),
            important: RefCell::default(),
            file: RefCell::default(),
            location: RefCell::default(),
            starts_on_error: Cell::new(true),
            clears_on_error: Cell::new(false),
        }
    }
}

fn write_line(file: &mut File, line: &str) -> io::Result<()> {
    let bytes: Vec<u8> = line
        .encode_utf16()
        .chain("\r\n".encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    file.write_all(&bytes)
}

impl Log {
    pub fn add(&self, text: &str, is_important: bool) {
        let line = format!("{} {text}", krkrz_tjs2::local_time());
        if let Some(file) = &mut *self.file.borrow_mut() {
            // 書き込めなくなっても、ゲームは続ける。
            let _ = write_line(file, &line);
        }
        if is_important {
            self.important.borrow_mut().push(line.clone());
        }
        let mut lines = self.lines.borrow_mut();
        lines.push_back(line);
        if lines.len() > KEPT_LINES {
            lines.pop_front();
        }
    }

    pub fn last(&self, count: usize) -> String {
        let lines = self.lines.borrow();
        lines
            .iter()
            .skip(lines.len().saturating_sub(count))
            .map(|line| format!("{line}\r\n"))
            .collect()
    }

    /// これまでの記録を `path` に書き、この後の記録も続けて書く。
    pub fn start_file(&self, path: &Path, clears: bool) -> io::Result<()> {
        if self.file.borrow().is_some() {
            return Ok(());
        }
        let is_new = clears || !path.exists();
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .append(!clears)
            .truncate(clears)
            .open(path)?;
        if is_new {
            file.write_all(&UTF16_MARK)?;
        }
        let separator = "=".repeat(78);
        write_line(&mut file, &format!("\r\n{separator}"))?;
        self.important
            .borrow()
            .iter()
            .try_for_each(|line| write_line(&mut file, line))?;
        write_line(&mut file, &separator)?;
        self.lines
            .borrow()
            .iter()
            .try_for_each(|line| write_line(&mut file, line))?;
        self.file.replace(Some(file));
        Ok(())
    }
}
