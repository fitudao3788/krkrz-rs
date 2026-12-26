//! 文章を音声にする。Windows の音声合成 (SAPI) を使い、ほかの環境では声がないことにする。

use krkrz_core::platform::Voice;

#[cfg(windows)]
mod sapi;

/// 使える声。初めのものが、標準の声。
pub fn voices() -> Vec<Voice> {
    #[cfg(windows)]
    return sapi::voices().unwrap_or_default();
    #[cfg(not(windows))]
    return Vec::new();
}

/// `text` を読む声を、WAV ファイルの中身で返す。`is_marked_up` なら、速さや高さの指定を含む XML として読む。
pub fn speak(_voice: &str, _text: &str, _is_marked_up: bool) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    return sapi::speak(_voice, _text, _is_marked_up);
    #[cfg(not(windows))]
    return Err("音声合成には対応していません".into());
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// 声が入っていない Windows では、何も確かめない。
    #[test]
    fn makes_a_wave_file() {
        let Some(voice) = voices().into_iter().next() else {
            return;
        };
        let bytes = speak(&voice.id, "<rate absspeed=\"3\">1 2 3</rate>", true).unwrap();
        assert!(bytes.starts_with(b"RIFF") && bytes.len() > 10_000);
        assert!(bytes[44..].iter().any(|byte| *byte != 0));
    }
}
