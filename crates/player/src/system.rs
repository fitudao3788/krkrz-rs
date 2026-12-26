//! ウィンドウの外で、OS に頼むこと。

use std::path::PathBuf;

use krkrz_core::platform::{FileRequest, Question};

pub trait System: Send + Sync {
    /// 知らせや質問を見せて、答えを待つ。
    fn ask(&self, question: Question, text: &str, caption: &str) -> bool;
    fn select_file(&self, request: &FileRequest) -> Option<PathBuf>;
    /// フォルダーをたどってファイルを選ぶときの、始まりの場所。たどれない機種では空。
    fn file_roots(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn show_page(&self, url: &str);
    fn clipboard_text(&self) -> Option<String>;
    fn set_clipboard_text(&self, text: &str);

    /// 文字の入力を始めるか終える。ウィンドウのしくみに任せるなら、偽を返す。
    fn use_keyboard(&self, _is_used: bool) -> bool {
        false
    }

    /// ウィンドウを閉じる前に、ゲームが失敗した理由を見せる。閉じたあとに見せるなら、何もしない。
    fn show_failure(&self, _error: &str) {}

    /// スクリプトの指定する URL を開く。ウェブページ以外は、プログラムの起動につながるので開かない。
    fn open_url(&self, url: &str) {
        if url.starts_with("https://") || url.starts_with("http://") {
            self.show_page(url);
        }
    }
}
