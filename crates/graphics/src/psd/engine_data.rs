//! 文字レイヤーの書式を表す、PDF に似た形式。

/// 壊れたファイルで、際限なく入れ子をたどらないための上限。
const MAX_DEPTH: usize = 200;
/// UTF-16 の文字列の先頭に付く印。
const MARK: [u8; 2] = [0xfe, 0xff];

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Dictionary(Vec<(String, Node)>),
    Array(Vec<Node>),
    Text(Vec<u8>),
    /// 書き方を保つため、書かれたままにしておく。
    Number(String),
    Bool(bool),
    Name(String),
}

struct Parser<'a>(&'a [u8]);

impl Parser<'_> {
    fn skip_spaces(&mut self) {
        self.0 = self.0.trim_ascii_start();
    }

    fn word(&mut self) -> String {
        let is_end = |byte: &u8| byte.is_ascii_whitespace() || b"/<>[]()".contains(byte);
        let length = self.0.iter().position(is_end).unwrap_or(self.0.len());
        let (word, rest) = self.0.split_at(length);
        self.0 = rest;
        String::from_utf8_lossy(word).into()
    }

    fn value(&mut self, depth: usize) -> Option<Node> {
        let depth = depth.checked_sub(1)?;
        self.skip_spaces();
        match self.0 {
            [b'<', b'<', rest @ ..] => {
                self.0 = rest;
                let members = self.members(depth);
                self.0 = self.0.strip_prefix(b">>").unwrap_or(self.0);
                Some(Node::Dictionary(members))
            }
            [b'[', rest @ ..] => {
                self.0 = rest;
                let mut items = Vec::new();
                loop {
                    self.skip_spaces();
                    match self.0 {
                        [] => break,
                        [b']', rest @ ..] => {
                            self.0 = rest;
                            break;
                        }
                        _ => items.push(self.value(depth)?),
                    }
                }
                Some(Node::Array(items))
            }
            [b'(', rest @ ..] => {
                self.0 = rest;
                Some(Node::Text(self.text()))
            }
            [b'/', rest @ ..] => {
                self.0 = rest;
                Some(Node::Name(self.word()))
            }
            _ => match self.word() {
                word if word.is_empty() => None,
                word if word == "true" || word == "false" => Some(Node::Bool(word == "true")),
                word => Some(Node::Number(word)),
            },
        }
    }

    fn members(&mut self, depth: usize) -> Vec<(String, Node)> {
        let mut members = Vec::new();
        loop {
            self.skip_spaces();
            let [b'/', rest @ ..] = self.0 else {
                return members;
            };
            self.0 = rest;
            let name = self.word();
            let Some(value) = self.value(depth) else {
                return members;
            };
            members.push((name, value));
        }
    }

    /// 対になっていない括弧と `\` の前には、`\` が付いている。
    fn text(&mut self) -> Vec<u8> {
        let (mut text, mut depth) = (Vec::new(), 1);
        while let [byte, rest @ ..] = self.0 {
            self.0 = rest;
            match byte {
                b'\\' => {
                    let [escaped, rest @ ..] = rest else { break };
                    self.0 = rest;
                    text.push(*escaped);
                    continue;
                }
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
            text.push(*byte);
        }
        text
    }
}

pub fn encode_text(units: &[u16]) -> Vec<u8> {
    let bytes = units.iter().flat_map(|unit| unit.to_be_bytes());
    MARK.into_iter().chain(bytes).collect()
}

/// 小数。1 より小さいときは、先頭の 0 を省く。
fn decimal(value: f64) -> String {
    let text = format!("{value:.8}");
    let text = text.trim_end_matches('0');
    let text = if text.ends_with('.') {
        format!("{text}0")
    } else {
        text.into()
    };
    if value.abs() < 1.0 && value != 0.0 {
        text.replacen("0.", ".", 1)
    } else {
        text
    }
}

impl From<f64> for Node {
    fn from(value: f64) -> Self {
        Self::Number(decimal(value))
    }
}

impl From<i32> for Node {
    fn from(value: i32) -> Self {
        Self::Number(value.to_string())
    }
}

impl From<bool> for Node {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl Node {
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let node = Parser(bytes).value(MAX_DEPTH)?;
        matches!(node, Self::Dictionary(_)).then_some(node)
    }

    /// 外側の括弧を省いた形を読む。
    pub fn read_bare(bytes: &[u8]) -> Option<Self> {
        let members = Parser(bytes).members(MAX_DEPTH);
        (!members.is_empty()).then_some(Self::Dictionary(members))
    }

    /// 字下げをした形で書く。
    pub fn write(&self) -> Vec<u8> {
        let mut out = b"\n\n".to_vec();
        self.write_indented(&mut out, Some(0));
        out
    }

    /// 1 行に詰めて、外側の括弧を省いた形で書く。
    pub fn write_bare(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_members(&mut out);
        out
    }

    fn write_scalar(&self, out: &mut Vec<u8>) {
        match self {
            Self::Text(text) => {
                out.push(b'(');
                for byte in text {
                    if b"\\()".contains(byte) {
                        out.push(b'\\');
                    }
                    out.push(*byte);
                }
                out.push(b')');
            }
            Self::Number(number) => out.extend(number.as_bytes()),
            Self::Bool(value) => out.extend(value.to_string().as_bytes()),
            Self::Name(name) => out.extend(format!("/{name}").as_bytes()),
            Self::Dictionary(_) | Self::Array(_) => {}
        }
    }

    /// `depth` がなければ、改行しない。
    fn write_indented(&self, out: &mut Vec<u8>, depth: Option<usize>) {
        let line = |out: &mut Vec<u8>| out.extend(depth.map(|_| b'\n'));
        let indent = |out: &mut Vec<u8>, depth: Option<usize>| match depth {
            Some(depth) => out.resize(out.len() + depth, b'\t'),
            None => out.push(b' '),
        };
        match self {
            Self::Dictionary(members) => {
                indent(out, depth);
                out.extend(b"<<");
                line(out);
                let inner = depth.map(|depth| depth + 1);
                for (name, value) in members {
                    indent(out, inner);
                    out.push(b'/');
                    out.extend(name.as_bytes());
                    match value {
                        Self::Dictionary(_) => {
                            line(out);
                            value.write_indented(out, inner);
                        }
                        Self::Array(items) => {
                            out.push(b' ');
                            let has_lines = matches!(items.first(), Some(Self::Dictionary(_)));
                            value.write_indented(out, inner.filter(|_| has_lines));
                        }
                        _ => {
                            out.push(b' ');
                            value.write_scalar(out);
                        }
                    }
                    line(out);
                }
                indent(out, depth);
                out.extend(b">>");
            }
            Self::Array(items) => {
                out.push(b'[');
                for item in items {
                    match (item, depth) {
                        (Self::Dictionary(_), _) => line(out),
                        (_, None) => out.push(b' '),
                        _ => {}
                    }
                    item.write_indented(out, depth);
                }
                match depth {
                    Some(_) => {
                        line(out);
                        indent(out, depth);
                    }
                    None => out.push(b' '),
                }
                out.push(b']');
            }
            _ => self.write_scalar(out),
        }
    }

    fn write_members(&self, out: &mut Vec<u8>) {
        if let Self::Dictionary(members) = self {
            for (name, value) in members {
                out.extend(format!(" /{name}").as_bytes());
                value.write_flat(out);
            }
        }
    }

    fn write_flat(&self, out: &mut Vec<u8>) {
        match self {
            Self::Dictionary(_) => {
                out.extend(b" <<");
                self.write_members(out);
                out.extend(b" >>");
            }
            Self::Array(items) => {
                out.extend(b" [");
                items.iter().for_each(|item| item.write_flat(out));
                out.extend(b" ]");
            }
            _ => {
                out.push(b' ');
                self.write_scalar(out);
            }
        }
    }

    pub fn get(&self, name: &str) -> Option<&Self> {
        match self {
            // 同じ名前が続くときは、後のものを使う。
            Self::Dictionary(members) => {
                let mut members = members.iter().rev();
                members.find(|(known, _)| known == name).map(|(_, value)| value)
            }
            _ => None,
        }
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Self> {
        match self {
            Self::Dictionary(members) => {
                let mut members = members.iter_mut().rev();
                members.find(|(known, _)| known == name).map(|(_, value)| value)
            }
            _ => None,
        }
    }

    pub fn find(&self, path: &[&str]) -> Option<&Self> {
        path.iter().try_fold(self, |node, name| node.get(name))
    }

    pub fn find_mut(&mut self, path: &[&str]) -> Option<&mut Self> {
        path.iter().try_fold(self, |node, name| node.get_mut(name))
    }

    pub fn set(&mut self, name: &str, value: impl Into<Self>) {
        if let Some(known) = self.get_mut(name) {
            *known = value.into();
        } else if let Self::Dictionary(members) = self {
            members.push((name.into(), value.into()));
        }
    }

    pub fn items(&self) -> &[Self] {
        match self {
            Self::Array(items) => items,
            _ => &[],
        }
    }

    pub fn items_mut(&mut self) -> Option<&mut Vec<Self>> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Number(number) => number.parse().ok(),
            _ => None,
        }
    }

    pub fn flag(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn text(&self) -> String {
        let Self::Text(bytes) = self else {
            return String::new();
        };
        let bytes = bytes.strip_prefix(&MARK).unwrap_or(bytes);
        let units: Vec<u16> = bytes
            .as_chunks()
            .0
            .iter()
            .copied()
            .map(u16::from_be_bytes)
            .collect();
        String::from_utf16_lossy(&units)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_written_form() {
        let written = b"\n\n<<\n\t/EngineDict\n\t<<\n\t\t/Text (\xfe\xff\0\\(\0a)\n\t\t/Runs [\n\t\t<<\n\t\t\t/Size .5\n\t\t>>\n\t\t<<\n\t\t\t/On true\n\t\t>>\n\t\t]\n\t\t/Lengths [ 1 2 ]\n\t\t/Kind /Point\n\t\t/Empty [ ]\n\t>>\n>>";
        let node = Node::read(written).unwrap();
        assert_eq!(node.find(&["EngineDict", "Text"]).unwrap().text(), "(a");
        assert_eq!(
            node.write().escape_ascii().to_string(),
            written.escape_ascii().to_string()
        );
    }

    #[test]
    fn keeps_the_bare_form() {
        let written = b" /0 << /1 [ 1.0 << /2 (a) >> ] >> /3 -.25";
        assert_eq!(Node::read_bare(written).unwrap().write_bare(), written);
    }

    #[test]
    fn shortens_decimals() {
        let written = [0.0, 12.0, 0.25, -0.5, 1.125].map(decimal);
        assert_eq!(written, ["0.0", "12.0", ".25", "-.5", "1.125"]);
    }
}
