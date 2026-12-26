//! E-mote のモデルを開くための鍵。`emoteplayer.dll` の中に、10 進数の文字列として置かれている。

const DIGITS: std::ops::RangeInclusive<usize> = 3..=10;

/// 鍵かもしれない数。モデルを実際に開いて、どれが正しいかを確かめること。
pub fn emote_key_candidates(library: &[u8]) -> Vec<u32> {
    let mut keys = Vec::new();
    for text in library.split(|byte| *byte == 0) {
        if DIGITS.contains(&text.len())
            && text.iter().all(u8::is_ascii_digit)
            && let Some(key) = std::str::from_utf8(text).ok().and_then(|text| text.parse().ok())
            && !keys.contains(&key)
        {
            keys.push(key);
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_whole_numbers() {
        assert_eq!(emote_key_candidates(b"\0x123\0"), []);
        assert_eq!(
            emote_key_candidates(b"\x90\x000123456\0ab\x00777\x0099999999999\x00777\0"),
            [123456, 777]
        );
    }
}
