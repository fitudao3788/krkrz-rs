//! 行とラベルに分けたシナリオと、その保持。

use std::{collections::HashMap, rc::Rc};

use krkrz_tjs2::{Error, Result, Str};

const LABEL: u16 = b'*' as u16;
const PAGE_SEPARATOR: u16 = b'|' as u16;
const TAB: u16 = b'\t' as u16;
const CR: u16 = b'\r' as u16;
const LF: u16 = b'\n' as u16;

/// 行に分けたシナリオ。
pub struct Scenario {
    pub lines: Vec<Str>,
    /// ラベルのある行の番号。同じ名前の 2 つ目以降は `*名前:2` のようになる。
    labels: HashMap<Str, usize>,
    names: HashMap<usize, Str>,
}

impl Scenario {
    pub fn new(name: &str, text: &[u16]) -> Result<Self> {
        let lines = split_lines(text);
        if lines.is_empty() {
            return Err(Error::message(format!("シナリオ {name} は空です")));
        }
        let mut scenario = Self {
            lines,
            labels: HashMap::new(),
            names: HashMap::new(),
        };
        scenario.find_labels()?;
        Ok(scenario)
    }

    // `Str` が内側で値を書き換えても、比べる結果とハッシュ値は変わらない。
    #[allow(clippy::mutable_key_type)]
    fn find_labels(&mut self) -> Result<()> {
        let mut counts: HashMap<Str, usize> = HashMap::new();
        let mut previous: Option<Str> = None;
        for (number, line) in self.lines.iter().enumerate() {
            let units = line.units();
            if units.len() < 2 || units[0] != LABEL {
                continue;
            }
            let end = units
                .iter()
                .position(|unit| *unit == PAGE_SEPARATOR)
                .unwrap_or(units.len());
            let mut label = Str::from_units(&units[..end]);
            if label.len() == 1 {
                label = previous.ok_or_else(|| Error::message("最初のラベルの名前は省略できません"))?;
            }
            previous = Some(label.clone());
            let count = counts.entry(label.clone()).or_default();
            *count += 1;
            if *count > 1 {
                label = label.concat(&Str::from(format!(":{count}").as_str()));
            }
            self.labels.insert(label.clone(), number);
            self.names.insert(number, label);
        }
        Ok(())
    }

    pub fn find(&self, label: &Str) -> Option<usize> {
        self.labels.get(label).copied()
    }

    pub fn label_at(&self, line: usize) -> Option<&Str> {
        self.names.get(&line)
    }

    /// `line` より前で、最も近いラベル。
    pub fn label_before(&self, line: usize) -> Option<(usize, &Str)> {
        (0..line)
            .rev()
            .find_map(|line| Some((line, self.label_at(line)?)))
    }
}

/// `*名前|見出し` の見出し。
pub fn page_name(line: &Str) -> Option<Str> {
    let position = line.units().iter().position(|unit| *unit == PAGE_SEPARATOR)?;
    Some(Str::from_units(&line.units()[position + 1..]))
}

fn split_lines(text: &[u16]) -> Vec<Str> {
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.iter().position(|unit| matches!(*unit, CR | LF));
        let line = &rest[..end.unwrap_or(rest.len())];
        let indent = line.iter().take_while(|unit| **unit == TAB).count();
        let is_last = end.is_none();
        if !(is_last && line.len() == indent) {
            lines.push(Str::from_units(&line[indent..]));
        }
        rest = match end {
            None => &[],
            Some(end) if rest[end..].starts_with(&[CR, LF]) => &rest[end + 2..],
            Some(end) => &rest[end + 1..],
        };
    }
    lines
}

/// 使ったシナリオを、いくつか覚えておく。
#[derive(Default)]
pub struct Cache(Vec<(String, Rc<Scenario>)>);

const CACHE_SIZE: usize = 8;

impl Cache {
    pub fn find(&mut self, name: &str) -> Option<Rc<Scenario>> {
        let position = self.0.iter().position(|(known, _)| known == name)?;
        let item = self.0.remove(position);
        self.0.push(item);
        self.0.last().map(|(_, scenario)| scenario.clone())
    }

    pub fn add(&mut self, name: &str, scenario: &Rc<Scenario>) {
        if self.0.len() == CACHE_SIZE {
            self.0.remove(0);
        }
        self.0.push((name.to_owned(), scenario.clone()));
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}
