//! PC の OS に頼むこと。

use std::{
    path::PathBuf,
    sync::{Mutex, PoisonError},
};

use krkrz_core::platform::{FileRequest, Question};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

use crate::system::System;

pub fn show_error(text: &str) {
    eprintln!("{text}");
    MessageDialog::new()
        .set_level(MessageLevel::Error)
        .set_title("krkrz-rs")
        .set_description(text)
        .show();
}

#[derive(Default)]
pub struct Desktop {
    /// 使うときに初めてつなぐ。
    clipboard: Mutex<Option<arboard::Clipboard>>,
}

impl Desktop {
    fn with_clipboard<T>(
        &self,
        operation: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
    ) -> Option<T> {
        let mut clipboard = self.clipboard.lock().unwrap_or_else(PoisonError::into_inner);
        if clipboard.is_none() {
            *clipboard = arboard::Clipboard::new().ok();
        }
        // ほかのプログラムが使用中なら、あきらめる。
        operation(clipboard.as_mut()?).ok()
    }
}

impl System for Desktop {
    fn ask(&self, question: Question, text: &str, caption: &str) -> bool {
        let buttons = match question {
            Question::Inform => MessageButtons::Ok,
            Question::YesNo => MessageButtons::YesNo,
        };
        MessageDialog::new()
            .set_title(caption)
            .set_description(text)
            .set_buttons(buttons)
            .show()
            == MessageDialogResult::Yes
    }

    fn select_file(&self, request: &FileRequest) -> Option<PathBuf> {
        let mut dialog = FileDialog::new()
            .set_title(&request.title)
            .set_file_name(&request.name);
        if let Some(folder) = &request.folder {
            dialog = dialog.set_directory(folder);
        }
        for (label, extensions) in &request.filters {
            let extensions = if extensions.is_empty() {
                vec!["*".into()]
            } else {
                extensions.clone()
            };
            dialog = dialog.add_filter(label, &extensions);
        }
        if request.is_save {
            dialog.save_file()
        } else {
            dialog.pick_file()
        }
    }

    #[cfg(windows)]
    fn file_roots(&self) -> Vec<PathBuf> {
        // SAFETY: 引数がなく、いつでも呼べる。
        let drives = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        ('A'..='Z')
            .enumerate()
            .filter(|(index, _)| drives >> index & 1 != 0)
            .map(|(_, letter)| format!("{letter}:\\").into())
            .collect()
    }

    #[cfg(not(windows))]
    fn file_roots(&self) -> Vec<PathBuf> {
        vec!["/".into()]
    }

    fn show_page(&self, url: &str) {
        if let Err(error) = open::that_detached(url) {
            eprintln!("{url} を開けません: {error}");
        }
    }

    fn clipboard_text(&self) -> Option<String> {
        self.with_clipboard(arboard::Clipboard::get_text)
    }

    fn set_clipboard_text(&self, text: &str) {
        self.with_clipboard(|clipboard| clipboard.set_text(text));
    }
}
