//! 設定ファイルと実行ファイルに書かれた、起動時の指定。

use std::collections::HashMap;

/// 起動時の指定を収めたリソースの番号。
const OPTION_RESOURCE: u32 = 139;

/// 先に加えた指定を優先する。名前は `-` で始まる。
#[derive(Clone, Default)]
pub struct Arguments(HashMap<String, String>);

impl Arguments {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    pub fn into_map(self) -> HashMap<String, String> {
        self.0
    }

    /// `-名前=値` の形の指定を加える。
    pub fn add(&mut self, argument: &str) {
        let (name, value) = argument.split_once('=').unwrap_or((argument, "yes"));
        self.0.entry(name.to_owned()).or_insert_with(|| unquote(value));
    }

    /// プログラムを起動するときのように、空白で区切った指定を加える。引用符の中の空白では区切らない。
    pub fn add_command_line(&mut self, line: &str) {
        let mut is_quoted = false;
        let words = line.split(|letter: char| {
            is_quoted ^= letter == '"';
            letter.is_whitespace() && !is_quoted
        });
        for word in words.filter(|word| word.trim_matches('"').starts_with('-')) {
            self.add(&word.replace('"', ""));
        }
    }

    /// `名前=値` が並んだ設定ファイルの内容を加える。
    pub fn add_lines(&mut self, bytes: &[u8]) {
        let text = krkrz_core::text::decode(bytes)
            .map(|units| String::from_utf16_lossy(&units))
            .unwrap_or_default();
        let lines = text
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with(';'));
        lines.for_each(|line| self.add(&format!("-{line}")));
    }
}

/// 引用符で囲まれていれば、TJS2 の文字列と同じように読む。
fn unquote(value: &str) -> String {
    let Some(quote) = value.chars().next().filter(|first| matches!(first, '"' | '\'')) else {
        return value.into();
    };
    let mut letters = value[1..].chars().peekable();
    let mut result = String::new();
    while let Some(letter) = letters.next().filter(|letter| *letter != quote) {
        if letter != '\\' {
            result.push(letter);
            continue;
        }
        result.push(match letters.next().unwrap_or(letter) {
            'x' | 'X' => {
                const LONGEST_CODE: usize = 4;
                let digits = std::iter::from_fn(|| letters.next_if(char::is_ascii_hexdigit));
                let code: String = digits.take(LONGEST_CODE).collect();
                let code = u32::from_str_radix(&code, 16).ok();
                code.and_then(char::from_u32).unwrap_or_default()
            }
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            escaped => escaped,
        });
    }
    result
}

fn word(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?).into())
}

fn long(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// 実行ファイルのリソースにある起動時の指定。
pub fn embedded(executable: &[u8]) -> Option<&[u8]> {
    const RESOURCE_DIRECTORY: usize = 2;
    let header = long(executable, 0x3c)?;
    if executable.get(header..header + 4)? != b"PE\0\0" {
        return None;
    }
    let optional = header + 24;
    let directories = optional
        + if word(executable, optional)? == 0x20b {
            112
        } else {
            96
        };
    let sections = optional + word(executable, header + 20)?;
    let section_count = word(executable, header + 6)?;
    // メモリ上での位置を、ファイルの中の位置に直す。
    let locate = |address: usize| {
        (0..section_count)
            .map(|index| sections + index * 40)
            .find_map(|section| {
                let start = long(executable, section + 12)?;
                let inside = address
                    .checked_sub(start)
                    .filter(|inside| *inside < long(executable, section + 16).unwrap_or(0))?;
                Some(long(executable, section + 20)? + inside)
            })
    };
    let root = locate(long(executable, directories + RESOURCE_DIRECTORY * 8)?)?;
    // 名前が条件に合う項目の指す先。
    let find = |folder: usize, matches: &dyn Fn(usize) -> bool| {
        let count = word(executable, folder + 12)? + word(executable, folder + 14)?;
        let entries = (0..count).map(|index| folder + 16 + index * 8);
        let entry = entries
            .into_iter()
            .find(|&entry| long(executable, entry).is_some_and(matches))?;
        Some(root + (long(executable, entry + 4)? & 0x7fff_ffff))
    };
    let is_text = |name: usize| {
        let name = root + (name & 0x7fff_ffff);
        word(executable, name) == Some(4) && executable.get(name + 2..name + 10) == Some(b"T\0E\0X\0T\0")
    };
    let kind = find(root, &is_text)?;
    let item = find(kind, &|name| name == OPTION_RESOURCE as usize)?;
    let data = find(item, &|_| true)?;
    let start = locate(long(executable, data)?)?;
    let content = executable.get(start..start + long(executable, data + 4)?)?;
    let end = content
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(content.len());
    Some(&content[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_first_argument() {
        let mut arguments = Arguments::default();
        arguments.add("-debug");
        arguments.add_lines(b"; comment\r\ndebug=no\r\ndatapath=\"$(exepath)\\\\save\"\r\n");
        assert_eq!(arguments.get("-debug"), Some("yes"));
        assert_eq!(arguments.get("-datapath"), Some("$(exepath)\\save"));
    }

    #[test]
    fn reads_command_line() {
        let mut arguments = Arguments::default();
        arguments.add_command_line(r#"game.exe -debug  "-font=A B" -size="1 2" -a=b"#);
        assert_eq!(arguments.get("-debug"), Some("yes"));
        assert_eq!(arguments.get("-font"), Some("A B"));
        assert_eq!(arguments.get("-size"), Some("1 2"));
        assert_eq!(arguments.get("-a"), Some("b"));
    }

    #[test]
    fn reads_character_codes() {
        assert_eq!(unquote(r#""\x6E\x6F""#), "no");
        assert_eq!(unquote(r#"'\x3042い\'\n'"#), "あい'\n");
    }
}
