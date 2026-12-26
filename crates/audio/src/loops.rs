//! ループ情報(`.sli`)。

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Condition {
    None,
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Lesser,
    LesserOrEqual,
}

impl Condition {
    fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "no" => Self::None,
            "eq" => Self::Equal,
            "ne" => Self::NotEqual,
            "gt" => Self::Greater,
            "ge" => Self::GreaterOrEqual,
            "lt" => Self::Lesser,
            "le" => Self::LesserOrEqual,
            _ => return None,
        })
    }

    pub fn holds(self, value: i32, reference: i32) -> bool {
        match self {
            Self::None => true,
            Self::Equal => value == reference,
            Self::NotEqual => value != reference,
            Self::Greater => value > reference,
            Self::GreaterOrEqual => value >= reference,
            Self::Lesser => value < reference,
            Self::LesserOrEqual => value <= reference,
        }
    }
}

/// `from` に達したときに `to` へ移る。
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub from: u64,
    pub to: u64,
    /// つなぎ目をなめらかにする。
    pub smooth: bool,
    pub condition: Condition,
    pub reference: i32,
    /// 条件に使うフラグの番号。
    pub flag: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub position: u64,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoopInfo {
    pub links: Vec<Link>,
    pub labels: Vec<Label>,
}

impl LoopInfo {
    pub fn parse(text: &str) -> Option<Self> {
        let mut info = if text.starts_with('#') {
            Self::parse_entries(text)?
        } else {
            Self::parse_simple(text)?
        };
        info.links.sort_by_key(|link| link.from);
        info.labels.sort_by_key(|label| label.position);
        Some(info)
    }

    fn parse_simple(text: &str) -> Option<Self> {
        let value = |name: &str| {
            let rest = &text[text.find(name)? + name.len()..];
            let digits = rest.split(|character: char| !character.is_ascii_digit()).next()?;
            digits.parse::<u64>().ok()
        };
        let (start, length) = (value("LoopStart=")?, value("LoopLength=")?);
        let link = Link {
            from: start + length,
            to: start,
            smooth: false,
            condition: Condition::None,
            reference: 0,
            flag: 0,
        };
        Some(Self {
            links: vec![link],
            labels: Vec::new(),
        })
    }

    fn parse_entries(text: &str) -> Option<Self> {
        let mut info = Self::default();
        let lines: Vec<_> = text.lines().filter(|line| !line.starts_with('#')).collect();
        let text = lines.join("\n");
        let mut rest = text.trim_start();
        while !rest.is_empty() {
            let (kind, body) = rest.split_once('{')?;
            let (fields, next) = parse_fields(body)?;
            let find = |name: &str| {
                fields
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.as_str())
            };
            match kind.trim().to_ascii_lowercase().as_str() {
                "link" => info.links.push(Link {
                    from: find("From")?.parse().ok()?,
                    to: find("To")?.parse().ok()?,
                    smooth: matches!(
                        find("Smooth").unwrap_or("").to_ascii_lowercase().as_str(),
                        "true" | "yes"
                    ),
                    condition: find("Condition").map_or(Some(Condition::None), Condition::parse)?,
                    reference: find("RefValue").map_or(Ok(0), str::parse).ok()?,
                    flag: find("CondVar").map_or(Ok(0), str::parse).ok()?,
                }),
                "label" => info.labels.push(Label {
                    position: find("Position")?.parse().ok()?,
                    name: find("Name")?.to_owned(),
                }),
                _ => return None,
            }
            rest = next.trim_start();
        }
        Some(info)
    }
}

/// `名前=値;` の並びを `}` まで読み、残りを返す。値は `'` で囲める。
fn parse_fields(mut rest: &str) -> Option<(Vec<(String, String)>, &str)> {
    let mut fields = Vec::new();
    loop {
        rest = rest.trim_start_matches(|character: char| character.is_whitespace() || character == ';');
        if let Some(next) = rest.strip_prefix('}') {
            return Some((fields, next));
        }
        let (name, value) = rest.split_once('=')?;
        let value = value.trim_start();
        let (value, next) = match value.strip_prefix('\'') {
            Some(quoted) => quoted.split_once('\'')?,
            None => {
                value.split_at(value.find(|character: char| character.is_whitespace() || character == ';')?)
            }
        };
        fields.push((name.trim().to_owned(), value.to_owned()));
        rest = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_formats() {
        let simple = LoopInfo::parse("LoopStart=100\r\nLoopLength=50\r\n").unwrap();
        assert_eq!((simple.links[0].from, simple.links[0].to), (150, 100));

        let text = "#2.00\r\n# comment\r\nLink { From=900; To=10; Smooth=True; Condition=ge; RefValue=2; CondVar=3; }\r\nLabel { Position=5; Name='a;b'; }\n";
        let info = LoopInfo::parse(text).unwrap();
        let link = Link {
            from: 900,
            to: 10,
            smooth: true,
            condition: Condition::GreaterOrEqual,
            reference: 2,
            flag: 3,
        };
        assert_eq!(info.links, [link]);
        assert_eq!(
            info.labels,
            [Label {
                position: 5,
                name: "a;b".into()
            }]
        );
        assert!(LoopInfo::parse("#2.00\nLink { From=1").is_none());
    }
}
