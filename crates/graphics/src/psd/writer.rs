//! ビッグエンディアンの値を、順に書き足す。

pub trait Writer {
    fn short(&mut self, value: u16);
    fn long(&mut self, value: u32);
    fn int(&mut self, value: i32) {
        self.long(value as u32);
    }
    /// 長さ。大きな形式 (PSB) では 8 バイトになるものがある。
    fn length(&mut self, value: usize, is_wide: bool);
    /// 長さと、その中身。
    fn sized(&mut self, content: &[u8]);
    fn double(&mut self, value: f64);
    /// 文字数に続く UTF-16 の文字列。
    fn text(&mut self, units: &[u16]);
    fn zeros(&mut self, count: usize);
}

impl Writer for Vec<u8> {
    fn short(&mut self, value: u16) {
        self.extend(value.to_be_bytes());
    }

    fn long(&mut self, value: u32) {
        self.extend(value.to_be_bytes());
    }

    fn length(&mut self, value: usize, is_wide: bool) {
        if is_wide {
            self.extend((value as u64).to_be_bytes());
        } else {
            self.long(value as u32);
        }
    }

    fn sized(&mut self, content: &[u8]) {
        self.length(content.len(), false);
        self.extend(content);
    }

    fn double(&mut self, value: f64) {
        self.extend(value.to_be_bytes());
    }

    fn text(&mut self, units: &[u16]) {
        self.length(units.len(), false);
        self.extend(units.iter().flat_map(|unit| unit.to_be_bytes()));
    }

    fn zeros(&mut self, count: usize) {
        self.resize(self.len() + count, 0);
    }
}
