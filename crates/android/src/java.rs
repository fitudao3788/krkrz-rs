//! Java でしかできないことを、`PlayerActivity` のメソッドで行う。

use std::{io, path::PathBuf};

use jni::{
    JavaVM, jni_sig,
    objects::{JObject, JString},
    strings::JNIString,
};
use krkrz_core::platform::{FileRequest, Question};
use krkrz_player::System;
use winit::platform::android::activity::AndroidApp;

#[derive(Clone)]
pub struct Java {
    app: AndroidApp,
}

impl Java {
    pub fn new(app: AndroidApp) -> Self {
        Self { app }
    }

    /// 文字列を 2 つ受け取り、1 つ返すメソッドを呼ぶ。失敗した理由は、Java 側が記録する。
    pub fn call(&self, method: &str, first: &str, second: &str) -> io::Result<String> {
        // SAFETY: OS から受け取ったもので、プロセスが終わるまで有効。
        let machine = unsafe { JavaVM::from_raw(self.app.vm_as_ptr().cast()) };
        let answer = machine.attach_current_thread(|env| -> jni::errors::Result<Option<String>> {
            // SAFETY: `app` が参照を持っているので、画面のオブジェクトは残っている。
            let activity = unsafe { JObject::from_raw(env, self.app.activity_as_ptr().cast()) };
            let (first, second) = (env.new_string(first)?, env.new_string(second)?);
            let signature = jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;");
            let answer = env
                .call_method(
                    &activity,
                    JNIString::new(method),
                    signature,
                    &[(&first).into(), (&second).into()],
                )?
                .l()?;
            if answer.is_null() {
                return Ok(None);
            }
            let answer = env.cast_local::<JString>(answer)?;
            Ok(Some(String::from(answer.mutf8_chars(env)?)))
        });
        answer
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::other(format!("{method} に失敗しました")))
    }

    pub fn inform(&self, text: &str) {
        let _ = self.call("inform", text, "krkrz-rs");
    }

    pub fn finish(&self) {
        let _ = self.call("close", "", "");
    }
}

impl System for Java {
    fn ask(&self, question: Question, text: &str, caption: &str) -> bool {
        let method = match question {
            Question::Inform => "inform",
            Question::YesNo => "confirm",
        };
        self.call(method, text, caption).is_ok()
    }

    fn show_failure(&self, error: &str) {
        self.inform(error);
    }

    /// 選んだファイルにはパスがないので、アプリの一時フォルダーを通してやり取りする。
    fn select_file(&self, request: &FileRequest) -> Option<PathBuf> {
        let method = if request.is_save { "saveFile" } else { "chooseFile" };
        self.call(method, &request.name, "").ok().map(PathBuf::from)
    }

    fn use_keyboard(&self, is_used: bool) -> bool {
        let _ = self.call("useKeyboard", if is_used { "show" } else { "" }, "");
        true
    }

    fn show_page(&self, url: &str) {
        let _ = self.call("openUrl", url, "");
    }

    fn clipboard_text(&self) -> Option<String> {
        self.call("clipboardText", "", "").ok()
    }

    fn set_clipboard_text(&self, text: &str) {
        let _ = self.call("setClipboardText", text, "");
    }
}
