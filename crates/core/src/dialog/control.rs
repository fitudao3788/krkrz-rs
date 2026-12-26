//! ダイアログの部品と、それに送られる Windows のメッセージ。

use krkrz_graphics::Rect;
use krkrz_tjs2::{Error, Result, Value};

mod style {
    pub const GROUP: i64 = 0x2_0000;
    pub const VISIBLE: i64 = 0x1000_0000;
    pub const DISABLED: i64 = 0x0800_0000;
}

mod message {
    pub const EDIT_LIMIT: i64 = 0xc5;
    pub const EDIT_READ_ONLY: i64 = 0xcf;
    pub const GET_CHECK: i64 = 0xf0;
    pub const SET_CHECK: i64 = 0xf1;
    pub const GET_STATE: i64 = 0xf2;
    pub const COMBO: Items = Items {
        add: 0x143,
        delete: 0x144,
        count: 0x146,
        current: 0x147,
        insert: 0x14a,
        clear: 0x14b,
        select: 0x14e,
    };
    pub const LIST: Items = Items {
        add: 0x180,
        delete: 0x182,
        count: 0x18b,
        current: 0x188,
        insert: 0x181,
        clear: 0x184,
        select: 0x186,
    };
    pub const LIST_MARK: i64 = 0x185;
    pub const LIST_IS_MARKED: i64 = 0x187;
    pub const LIST_TOP: i64 = 0x18e;
    pub const LIST_SET_TOP: i64 = 0x197;
    pub const PROGRESS: Progress = Progress {
        range: 0x401,
        set: 0x402,
        advance: 0x403,
        interval: 0x404,
        step: 0x405,
        range_32: 0x406,
        get: 0x408,
        endless: 0x40a,
    };
    pub const SLIDER_GET: i64 = 0x400;
    pub const SLIDER_SET: i64 = 0x405;
    pub const SLIDER_RANGE: i64 = 0x406;
    pub const SLIDER_FIRST: i64 = 0x407;
    pub const SLIDER_LAST: i64 = 0x408;
    pub const SLIDER_INTERVAL: i64 = 0x414;

    pub struct Progress {
        pub range: i64,
        pub set: i64,
        pub advance: i64,
        pub interval: i64,
        pub step: i64,
        pub range_32: i64,
        pub get: i64,
        pub endless: i64,
    }

    /// 一覧とドロップダウンで、番号だけが違うもの。
    pub struct Items {
        pub add: i64,
        pub delete: i64,
        pub count: i64,
        pub current: i64,
        pub insert: i64,
        pub clear: i64,
        pub select: i64,
    }
}

/// 項目がないことを表す返り値。
const NONE: i64 = -1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Group,
    Label {
        align: Align,
        /// 縦の中央に 1 行で書く。
        is_centered: bool,
        is_sunken: bool,
    },
    Button {
        is_default: bool,
    },
    /// 押したときに、自分で印を付け替えるかどうかも持つ。
    Check {
        is_automatic: bool,
    },
    Radio {
        is_automatic: bool,
    },
    Field {
        is_multiline: bool,
        is_read_only: bool,
    },
    List {
        is_multiple: bool,
    },
    Choice,
    Slider,
    /// 進み具合を表す帯。
    Progress,
    Unknown,
}

impl Kind {
    /// `class` は、部品の種類の番号か名前。
    fn new(class: &Value, style: i64) -> Result<Self> {
        let class = match class {
            Value::Integer(number) => *number,
            other => match other.string()?.to_string().to_lowercase().as_str() {
                "button" => 0x80,
                "edit" => 0x81,
                "static" => 0x82,
                "listbox" => 0x83,
                "combobox" => 0x85,
                "msctls_trackbar32" => return Ok(Self::Slider),
                "msctls_progress32" => return Ok(Self::Progress),
                _ => return Ok(Self::Unknown),
            },
        };
        let has = |flag: i64| style & flag != 0;
        Ok(match class {
            0x80 => match style & 0xf {
                button @ (0 | 1) => Self::Button {
                    is_default: button == 1,
                },
                4 => Self::Radio { is_automatic: false },
                7 => Self::Group,
                9 => Self::Radio { is_automatic: true },
                check => Self::Check {
                    is_automatic: check == 3,
                },
            },
            0x81 => Self::Field {
                is_multiline: has(0x4),
                is_read_only: has(0x800),
            },
            0x82 => match style & 0x1f {
                align @ 0..=2 => Self::Label {
                    align: [Align::Left, Align::Center, Align::Right][align as usize],
                    is_centered: has(0x200),
                    is_sunken: has(0x1000),
                },
                _ => Self::Unknown,
            },
            0x83 => Self::List {
                is_multiple: has(0x8) || has(0x800),
            },
            0x85 => Self::Choice,
            _ => Self::Unknown,
        })
    }
}

/// 位置と大きさは、文字の大きさで決まるダイアログ用の単位で表す。
#[derive(Clone, Debug)]
pub struct Control {
    pub id: i64,
    pub kind: Kind,
    pub area: Rect,
    pub text: String,
    /// 見本を書くためのフォント。
    pub face: Option<String>,
    pub is_visible: bool,
    pub is_enabled: bool,
    /// ここから次の印までが、1 つだけ選べる組になる。
    pub starts_group: bool,
    pub is_checked: bool,
    pub items: Vec<String>,
    pub current: Option<usize>,
    /// 複数を選べる一覧で、項目ごとに選ばれているかどうか。
    pub marks: Vec<bool>,
    /// 最初に見えている行。
    pub top: usize,
    pub range: (i64, i64),
    pub position: i64,
    pub interval: i64,
    /// 終わりがわからないので、帯を流し続ける。
    pub is_endless: bool,
    pub text_limit: usize,
}

impl Control {
    pub fn new(id: i64, kind: Kind, area: Rect, text: &str) -> Self {
        Self {
            id,
            kind,
            area,
            text: text.into(),
            face: None,
            is_visible: true,
            is_enabled: true,
            starts_group: false,
            is_checked: false,
            items: Vec::new(),
            current: None,
            marks: Vec::new(),
            top: 0,
            range: (0, 100),
            position: 0,
            interval: 1,
            is_endless: false,
            text_limit: usize::MAX,
        }
    }

    /// テンプレートの 1 項目を読む。
    pub fn read(template: &Value) -> Result<Self> {
        let template = template.object()?;
        let int = |name: &str| template.get(name)?.int();
        let style = int("style")?;
        let length = |name: &str| int(name).map(|length| length as i32);
        let area = Rect::new(length("x")?, length("y")?, length("cx")?, length("cy")?);
        let kind = Kind::new(&template.get("windowClass")?, style)?;
        let text = template.get("title")?.string()?.to_string();
        Ok(Self {
            is_visible: style & style::VISIBLE != 0,
            is_enabled: style & style::DISABLED == 0,
            starts_group: style & style::GROUP != 0,
            ..Self::new(int("id")?, kind, area, &text)
        })
    }

    /// キーやマウスで操作できるかどうか。
    pub fn can_operate(&self) -> bool {
        self.is_visible
            && self.is_enabled
            && !matches!(
                self.kind,
                Kind::Group | Kind::Label { .. } | Kind::Progress | Kind::Unknown
            )
    }

    pub fn is_selected(&self, item: usize) -> bool {
        match self.kind {
            Kind::List { is_multiple: true } => self.marks.get(item).copied().unwrap_or(false),
            _ => self.current == Some(item),
        }
    }

    pub fn slide_to(&mut self, position: i64) {
        let (first, last) = self.range;
        self.position = position.min(last).max(first);
    }

    fn insert(&mut self, index: usize, text: String) -> i64 {
        let index = index.min(self.items.len());
        self.items.insert(index, text);
        self.marks.insert(index, false);
        self.current = self
            .current
            .map(|current| current + usize::from(current >= index));
        index as i64
    }

    fn delete(&mut self, index: usize) -> i64 {
        if index >= self.items.len() {
            return NONE;
        }
        self.items.remove(index);
        self.marks.remove(index);
        self.current = match self.current {
            Some(current) if current == index => None,
            Some(current) if current > index => Some(current - 1),
            current => current,
        };
        self.items.len() as i64
    }

    fn change_items(
        &mut self,
        numbers: &message::Items,
        message: i64,
        first: i64,
        second: &Value,
    ) -> Result<i64> {
        let index = usize::try_from(first).unwrap_or(usize::MAX);
        Ok(if message == numbers.add {
            self.insert(usize::MAX, second.string()?.to_string())
        } else if message == numbers.insert {
            self.insert(index, second.string()?.to_string())
        } else if message == numbers.delete {
            self.delete(index)
        } else if message == numbers.clear {
            self.items.clear();
            self.marks.clear();
            (self.current, self.top) = (None, 0);
            0
        } else if message == numbers.count {
            self.items.len() as i64
        } else if message == numbers.current {
            self.current.map_or(NONE, |current| current as i64)
        } else if message == numbers.select {
            self.current = Some(index).filter(|index| *index < self.items.len());
            self.current.map_or(NONE, |current| current as i64)
        } else {
            0
        })
    }

    fn change_progress(&mut self, message: i64, first: i64, second: i64) -> i64 {
        const NUMBERS: message::Progress = message::PROGRESS;
        let before = self.position;
        if message == NUMBERS.range {
            self.range = (second & 0xffff, second >> 16 & 0xffff);
        } else if message == NUMBERS.range_32 {
            self.range = (first, second);
        } else if message == NUMBERS.set {
            self.slide_to(first);
        } else if message == NUMBERS.advance {
            self.slide_to(before + first);
        } else if message == NUMBERS.interval {
            return std::mem::replace(&mut self.interval, first);
        } else if message == NUMBERS.step {
            self.slide_to(before + self.interval);
        } else if message == NUMBERS.endless {
            self.is_endless = first != 0;
        } else if message != NUMBERS.get {
            return 0;
        }
        before
    }

    /// `first` と `second` は、メッセージの wParam と lParam。
    pub fn receive(&mut self, message: i64, first: i64, second: &Value) -> Result<i64> {
        let number = || match second {
            Value::Void => Ok::<_, Error>(0),
            value => value.int(),
        };
        let index = usize::try_from(first).unwrap_or(usize::MAX);
        match (self.kind, message) {
            (Kind::Button { .. } | Kind::Check { .. } | Kind::Radio { .. }, _) => match message {
                message::GET_CHECK | message::GET_STATE => return Ok(self.is_checked.into()),
                message::SET_CHECK => self.is_checked = first != 0,
                _ => {}
            },
            (Kind::Field { .. }, message::EDIT_LIMIT) => {
                self.text_limit = if first > 0 { index } else { usize::MAX };
            }
            (Kind::Field { is_multiline, .. }, message::EDIT_READ_ONLY) => {
                self.kind = Kind::Field {
                    is_multiline,
                    is_read_only: first != 0,
                };
            }
            (Kind::List { .. }, message::LIST_MARK) => match number()? {
                NONE => self.marks.fill(first != 0),
                index => {
                    if let Some(mark) = usize::try_from(index)
                        .ok()
                        .and_then(|index| self.marks.get_mut(index))
                    {
                        *mark = first != 0;
                    }
                }
            },
            (Kind::List { .. }, message::LIST_IS_MARKED) => return Ok(self.is_selected(index).into()),
            (Kind::List { .. }, message::LIST_TOP) => return Ok(self.top as i64),
            (Kind::List { .. }, message::LIST_SET_TOP) => {
                self.top = index.min(self.items.len().saturating_sub(1));
            }
            (Kind::List { .. }, _) => return self.change_items(&message::LIST, message, first, second),
            (Kind::Choice, _) => return self.change_items(&message::COMBO, message, first, second),
            (Kind::Progress, _) => return Ok(self.change_progress(message, first, number()?)),
            (Kind::Slider, message::SLIDER_GET) => return Ok(self.position),
            (Kind::Slider, message::SLIDER_SET) => self.slide_to(number()?),
            (Kind::Slider, message::SLIDER_RANGE) => {
                let range = number()?;
                self.range = (range & 0xffff, range >> 16 & 0xffff);
                self.slide_to(self.position);
            }
            (Kind::Slider, message::SLIDER_FIRST) => {
                self.range.0 = number()?;
                self.slide_to(self.position);
            }
            (Kind::Slider, message::SLIDER_LAST) => {
                self.range.1 = number()?;
                self.slide_to(self.position);
            }
            (Kind::Slider, message::SLIDER_INTERVAL) => self.interval = first.max(1),
            _ => {}
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn control(kind: Kind) -> Control {
        Control::new(1, kind, Rect::new(0, 0, 100, 50), "")
    }

    fn send(control: &mut Control, message: i64, first: i64, second: impl Into<Value>) -> i64 {
        control.receive(message, first, &second.into()).unwrap()
    }

    #[test]
    fn reads_kinds() {
        let kind = |class: i64, style| Kind::new(&class.into(), style).unwrap();
        assert_eq!(kind(0x80, 0x1000_0001), Kind::Button { is_default: true });
        assert_eq!(kind(0x80, 0x1001_0003), Kind::Check { is_automatic: true });
        assert_eq!(kind(0x80, 7), Kind::Group);
        assert_eq!(kind(0x83, 0x801), Kind::List { is_multiple: true });
        assert_eq!(Kind::new(&"msctls_trackbar32".into(), 1).unwrap(), Kind::Slider);
    }

    #[test]
    fn keeps_items() {
        let mut choice = control(Kind::Choice);
        assert_eq!(send(&mut choice, message::COMBO.current, 0, 0), NONE);
        assert_eq!(send(&mut choice, message::COMBO.add, 0, "一"), 0);
        assert_eq!(send(&mut choice, message::COMBO.add, 0, "二"), 1);
        assert_eq!(send(&mut choice, message::COMBO.select, 1, 0), 1);
        assert_eq!(send(&mut choice, message::COMBO.delete, 0, 0), 1);
        assert_eq!(send(&mut choice, message::COMBO.current, 0, 0), 0);
        assert_eq!(send(&mut choice, message::COMBO.select, 5, 0), NONE);
    }

    #[test]
    fn marks_several_items() {
        let mut list = control(Kind::List { is_multiple: true });
        for _ in 0..3 {
            send(&mut list, message::LIST.add, 0, "項目");
        }
        send(&mut list, message::LIST_MARK, 1, NONE);
        send(&mut list, message::LIST_MARK, 0, 1);
        let marks = [0, 1, 2].map(|index| send(&mut list, message::LIST_IS_MARKED, index, 0));
        assert_eq!(marks, [1, 0, 1]);
    }

    #[test]
    fn shows_progress() {
        let mut bar = control(Kind::Progress);
        send(&mut bar, message::PROGRESS.range, 0, 10000 << 16);
        send(&mut bar, message::PROGRESS.set, 20000, 0);
        assert_eq!(send(&mut bar, message::PROGRESS.get, 0, 0), 10000);
        assert!(!bar.can_operate());
    }

    #[test]
    fn slides_within_the_range() {
        let mut slider = control(Kind::Slider);
        send(&mut slider, message::SLIDER_FIRST, 0, -10);
        send(&mut slider, message::SLIDER_LAST, 0, 10);
        send(&mut slider, message::SLIDER_SET, 1, 50);
        assert_eq!(send(&mut slider, message::SLIDER_GET, 0, 0), 10);
    }
}
