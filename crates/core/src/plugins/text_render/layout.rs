//! 装飾の指定を含む文章を、1 文字ずつの位置と表示時刻に分ける。
//!
//! 位置は、行に沿った向き (`along`) と、行の並ぶ向き (`across`) で表す。

use krkrz_tjs2::{Result, Str};

use super::{
    ruby::{Ruby, distribute},
    style::Style,
};

/// 字の大きさなど、スクリプトに問い合わせるもの。
pub trait Context {
    /// 字体が変わったことを伝える。`style` を変えてもよい。
    fn font_changed(&self, style: &mut Style) -> Result<()>;
    /// 行に沿った長さ。
    fn text_length(&self, text: &Str, size: f64, is_vertical: bool) -> Result<f64>;
    /// 幅と高さ。
    fn graph_size(&self, name: &Str) -> Result<(f64, f64)>;
    fn evaluate(&self, expression: &Str) -> Result<Str>;
    /// ラベルの時刻。
    fn label_time(&self, name: &Str) -> Result<f64>;
}

#[derive(Clone)]
pub struct Character {
    pub text: Str,
    pub is_graph: bool,
    pub along: f64,
    /// 行の並ぶ向きの、字の始まり。
    pub across: f64,
    pub length: f64,
    /// 行の並ぶ向きの大きさ。
    pub thickness: f64,
    pub size: f64,
    pub style: Style,
    pub rubies: Vec<Ruby>,
    /// リンクの番号。
    pub link: Option<usize>,
    /// 何行目か。
    pub line: usize,
    /// 表示を始める時刻。
    pub time: f64,
}

/// 進むのに鍵入力を待つところ。
#[derive(Clone, Copy)]
pub struct KeyWait {
    pub position: usize,
    pub time: f64,
}

/// 文章の中にあっても効かせない指定。
#[derive(Clone, Default)]
pub struct Ignored {
    pub color: bool,
    pub size: bool,
    pub delay: bool,
    /// 行が多すぎること。
    pub over: bool,
    /// 幅と高さの限界。
    pub over_x: bool,
    pub over_y: bool,
    pub ruby: bool,
    /// 太字、斜体、影、縁取り。
    pub emphasis: bool,
    pub face: bool,
    /// 左右のそろえ方と字の間隔。
    pub arrangement: bool,
}

/// 1 文字ごとの表示時間。
#[derive(Clone, Copy)]
enum Pace {
    /// `render` に渡された時間に対する割合。
    Ratio(f64),
    Fixed(f64),
}

impl Pace {
    fn apply(self, interval: f64) -> f64 {
        match self {
            Self::Ratio(ratio) => interval * ratio,
            Self::Fixed(time) => time,
        }
    }
}

#[derive(Clone)]
pub struct Options {
    /// 行の先頭に置かない文字。
    pub following: Str,
    /// 行の末尾に置かない文字。
    pub leading: Str,
    /// 字下げを始める文字と終える文字。
    pub begin: Str,
    pub end: Str,
    /// 行の端からはみ出してよい、行頭に置けない文字の数。
    pub hanging: usize,
    /// 空白のある行でも、語の途中で分ける。
    pub breaks_words: bool,
    pub ignored: Ignored,
    /// 字の幅に応じて表示時間を変える。
    pub scales_time: bool,
    pub is_vertical: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            following: Str::empty(),
            leading: Str::empty(),
            begin: Str::empty(),
            end: Str::empty(),
            hanging: 0,
            breaks_words: true,
            ignored: Ignored::default(),
            scales_time: false,
            is_vertical: false,
        }
    }
}

/// `render` に渡された指定。
#[derive(Clone, Copy)]
pub struct Request {
    /// 行頭の括弧で字下げする。負なら、最初の括弧を行の外に出す。
    pub auto_indent: i32,
    /// 1 文字ごとの表示時間。
    pub interval: f64,
    /// 0 でなければ、全体の表示時間をこの長さにする。
    pub total: f64,
}

/// 読みがなと、それをかける文字。
#[derive(Default)]
struct PendingRuby {
    text: Str,
    /// あと何文字ためるか。0 なら、次の文字で決まる。
    remaining: usize,
    parents: Vec<Str>,
}

/// 組んでいる途中の行。
#[derive(Default)]
struct Line {
    characters: Vec<Character>,
    /// 今までに置いた文字の範囲。次の行へ送った文字も含む。
    start: f64,
    end: f64,
    /// 行の端からはみ出させている文字の数。
    hanging: usize,
}

pub struct Layout {
    pub options: Options,
    pub default: Style,
    pub style: Style,
    pub font_scale: f64,
    /// `calcShowCount` などでの、時刻の倍率。
    pub time_scale: f64,
    pub size: (f64, f64),
    /// 確定した行の文字。
    pub characters: Vec<Character>,
    pub key_waits: Vec<KeyWait>,
    /// リンクの名前。番号は、指定された順。
    pub links: Vec<Str>,
    time: f64,
    /// 最後の文字が、基準の速さで出終わる時刻。
    pub delay: f64,
    /// 飾りの指定を除いた、行ごとの文章。
    pub plain: String,
    /// 置いた文字の数。範囲をはみ出した文字も含む。
    pub count: usize,
    pub is_over: bool,
    /// 行の並ぶ向きの範囲。`finish` で決まる。
    depth: (f64, f64),
    /// 上下にそろえるために動かす量。
    shift: f64,
    /// 確定した行の、行に沿った範囲。
    extent: Option<(f64, f64)>,
    /// 確定した行の始まりと終わり。
    lines: Vec<(f64, f64)>,
    line: Line,
    along: f64,
    across: f64,
    indent: f64,
    pace: Pace,
    link: Option<usize>,
    /// これより前の時刻は、もう変えない。
    fixed_time: f64,
    ruby: PendingRuby,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            options: Options::default(),
            default: Style::default(),
            style: Style::default(),
            font_scale: 1.0,
            time_scale: 1.0,
            size: (0.0, 0.0),
            characters: Vec::new(),
            key_waits: Vec::new(),
            links: Vec::new(),
            time: 0.0,
            delay: 0.0,
            plain: String::new(),
            count: 0,
            is_over: false,
            depth: (0.0, 0.0),
            shift: 0.0,
            extent: None,
            lines: Vec::new(),
            line: Line::default(),
            along: 0.0,
            across: 0.0,
            indent: 0.0,
            pace: Pace::Ratio(1.0),
            link: None,
            fixed_time: 0.0,
            ruby: PendingRuby::default(),
        }
    }
}

fn contains(set: &Str, character: &Str) -> bool {
    character
        .units()
        .first()
        .is_some_and(|unit| set.units().contains(unit))
}

/// 命令の引数を読み進める。
struct Reader<'a> {
    units: &'a [u16],
    position: usize,
}

impl Reader<'_> {
    fn next(&mut self) -> Option<u16> {
        let unit = self.units.get(self.position).copied();
        self.position += 1;
        unit
    }

    fn peek(&self) -> Option<u8> {
        u8::try_from(*self.units.get(self.position)?).ok()
    }

    fn until(&mut self, end: u8) -> Str {
        let rest = self.units.get(self.position..).unwrap_or_default();
        let length = rest
            .iter()
            .position(|unit| *unit == u16::from(end))
            .unwrap_or(rest.len());
        self.position += length + 1;
        Str::from_units(&rest[..length])
    }

    /// 数字の並びを読む。すぐ後ろの `;` は読み飛ばす。
    fn number(&mut self) -> Option<f64> {
        let start = self.position;
        while self.peek().is_some_and(|unit| unit.is_ascii_digit()) {
            self.position += 1;
        }
        let digits = String::from_utf16_lossy(&self.units[start..self.position]);
        if self.peek() == Some(b';') {
            self.position += 1;
        }
        digits.parse().ok()
    }

    fn signed_number(&mut self) -> Option<f64> {
        let is_negative = self.peek() == Some(b'-');
        self.position += usize::from(is_negative);
        let number = self.number()?;
        Some(if is_negative { -number } else { number })
    }

    /// `0` か `1`。ほかの文字なら、既定の値にする。
    fn switch(&mut self, default: bool) -> bool {
        match self.next() {
            Some(0x30) => false,
            Some(0x31) => true,
            _ => default,
        }
    }

    /// サロゲートペアは 1 文字として読む。
    fn character(&mut self, first: u16) -> Str {
        if (0xd800..0xdc00).contains(&first)
            && let Some(second) = self.next()
        {
            return Str::from_units([first, second]);
        }
        Str::from_units([first])
    }
}

/// 透明度を除いた色を読む。
fn color(text: &str) -> u32 {
    let digits: String = text.trim().chars().take_while(char::is_ascii_hexdigit).collect();
    let value = u64::from_str_radix(&digits, 16).unwrap_or(0).min(0x7fff_ffff);
    0xff00_0000 | value as u32
}

impl Layout {
    pub fn clear(&mut self) {
        *self = Self {
            options: self.options.clone(),
            default: self.default.clone(),
            style: self.default.clone(),
            font_scale: self.font_scale,
            time_scale: self.time_scale,
            size: self.size,
            ..Self::default()
        };
    }

    pub fn reset_font(&mut self) {
        self.style.copy_font(&self.default);
    }

    /// 行の長さの限界と、行の並ぶ向きの限界。
    fn limits(&self) -> (f64, f64) {
        let (width, height) = self.size;
        if self.options.is_vertical {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// 行の長さの限界と、行の並ぶ向きの限界を無視するか。
    fn ignores_limits(&self) -> (bool, bool) {
        let ignored = &self.options.ignored;
        let (length, depth) = if self.options.is_vertical {
            (ignored.over_y, ignored.over_x)
        } else {
            (ignored.over_x, ignored.over_y)
        };
        (length, depth || ignored.over)
    }

    /// すべての行が入ったかどうかを返す。
    pub fn render(&mut self, text: &Str, request: Request, context: &impl Context) -> Result<bool> {
        (self.time, self.fixed_time, self.delay) = (0.0, 0.0, 0.0);
        let first = (self.characters.len(), self.line.characters.len());
        context.font_changed(&mut self.style)?;
        let fits = self.parse(text, request, first, context)?.is_some();
        if request.total > 0.0 {
            self.reach(request.total, true, first);
        }
        Ok(fits)
    }

    /// 時刻を `target` まで進める。過ぎていれば、決まっていない分の時刻を縮める。
    fn reach(&mut self, target: f64, stretches: bool, first: (usize, usize)) {
        if target <= self.fixed_time {
            return;
        }
        let (start, length) = (self.fixed_time, self.time - self.fixed_time);
        if length > 0.0 && (self.time > target || stretches) {
            let ratio = (target - start) / length;
            let characters = self.characters.iter_mut().skip(first.0);
            let characters = characters.chain(self.line.characters.iter_mut().skip(first.1));
            let times = characters.map(|character| &mut character.time);
            let waits = self.key_waits.iter_mut().map(|wait| &mut wait.time);
            for time in times.chain(waits).filter(|time| **time >= start) {
                *time = start + (*time - start) * ratio;
            }
        }
        (self.time, self.fixed_time, self.delay) = (target, target, target);
    }

    /// 行があふれると、そこで終えて `None` を返す。
    fn parse(
        &mut self,
        text: &Str,
        request: Request,
        first: (usize, usize),
        context: &impl Context,
    ) -> Result<Option<()>> {
        let mut reader = Reader {
            units: text.units(),
            position: 0,
        };
        while let Some(unit) = reader.next() {
            let fits = match u8::try_from(unit).unwrap_or_default() {
                b'%' => self.decorate(&mut reader, request, first, context)?,
                b'\\' => match reader
                    .next()
                    .map(|unit| (u8::try_from(unit).unwrap_or_default(), unit))
                {
                    Some((b'n', _)) => self.new_line(),
                    Some((b't', _)) => self.push(Str::from("\t"), request, context)?,
                    Some((b'i', _)) => {
                        self.indent = self.along;
                        Some(())
                    }
                    Some((b'r', _)) => {
                        self.indent = 0.0;
                        Some(())
                    }
                    // 1 文字分の空き。
                    Some((b'w', _)) => {
                        self.along += self.style.size * self.font_scale;
                        Some(())
                    }
                    Some((b'k', _)) => {
                        self.key_waits.push(KeyWait {
                            position: self.count,
                            time: self.time,
                        });
                        Some(())
                    }
                    Some((b'x', _)) | None => Some(()),
                    Some((_, unit)) => self.push(reader.character(unit), request, context)?,
                },
                b'[' => {
                    self.read_ruby(&reader.until(b']').to_string());
                    Some(())
                }
                b'#' => {
                    let text = reader.until(b';').to_string();
                    if !self.options.ignored.color {
                        self.style.color = if text.is_empty() {
                            self.default.color
                        } else {
                            color(&text)
                        };
                    }
                    Some(())
                }
                b'&' => {
                    let name = reader.until(b';');
                    if name.is_empty() {
                        continue;
                    }
                    let (width, height) = context.graph_size(&name)?;
                    let graph = if self.options.is_vertical {
                        self.character(name, height, width, height)
                    } else {
                        self.character(name, width, height, height)
                    };
                    self.place(
                        Character {
                            is_graph: true,
                            ..graph
                        },
                        request,
                    )
                }
                // 式の値の中の命令は効かず、そのまま文字になる。
                b'$' => {
                    let value = context.evaluate(&reader.until(b';'))?;
                    self.push_all(&value, request, context)?
                }
                b'\n' => self.new_line(),
                _ => self.push(reader.character(unit), request, context)?,
            };
            if fits.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(()))
    }

    /// `[読み,数]`。数があれば、続く「数 + 1」文字に、読みを 1 文字ずつ割り当てる。
    fn read_ruby(&mut self, content: &str) {
        if self.options.ignored.ruby {
            return;
        }
        let (text, count) = content.split_once(',').unwrap_or((content, ""));
        let digits: String = count.trim().chars().take_while(char::is_ascii_digit).collect();
        self.ruby.text = text.into();
        self.ruby.remaining = digits.parse().unwrap_or(0);
    }

    fn decorate(
        &mut self,
        reader: &mut Reader,
        request: Request,
        first: (usize, usize),
        context: &impl Context,
    ) -> Result<Option<()>> {
        let Some(unit) = reader.next() else {
            return Ok(Some(()));
        };
        let ignored = self.options.ignored.clone();
        let mut style = self.style.clone();
        let default = &self.default;
        match u8::try_from(unit).unwrap_or_default() {
            b'f' => {
                let face = reader.until(b';');
                if !ignored.face {
                    style.face = if face.is_empty() {
                        default.face.clone()
                    } else {
                        face
                    };
                }
            }
            command @ (b'b' | b'i' | b's' | b'e') => {
                let (target, default) = match command {
                    b'b' => (&mut style.bold, default.bold),
                    b'i' => (&mut style.italic, default.italic),
                    b's' => (&mut style.shadow, default.shadow),
                    _ => (&mut style.edge, default.edge),
                };
                let value = reader.switch(default);
                if !ignored.emphasis {
                    *target = value;
                }
            }
            command @ (b'B' | b'S' | b';' | b'0'..=b'9') => {
                let size = match command {
                    b'B' => default.big_size,
                    b'S' => default.small_size,
                    b';' => default.size,
                    _ => {
                        reader.position -= 1;
                        let percent = reader.number().filter(|percent| *percent > 0.0);
                        default.size * percent.unwrap_or(100.0) / 100.0
                    }
                };
                if !ignored.size {
                    style.size = size;
                }
            }
            b'r' => style.copy_look(default),
            b'p' => {
                let pitch = reader.signed_number().unwrap_or(default.pitch);
                if !ignored.arrangement {
                    style.pitch = pitch;
                }
            }
            command @ (b'L' | b'C' | b'R') => {
                if !ignored.arrangement {
                    style.align = match command {
                        b'L' => -1,
                        b'C' => 0,
                        _ => 1,
                    };
                }
            }
            b'l' => {
                let name = reader.until(b';');
                self.link = (!name.is_empty()).then(|| {
                    self.links.push(name);
                    self.links.len() - 1
                });
            }
            b'n' => {
                let count = reader.number().map_or(1, |count| count as usize);
                for _ in 0..count {
                    if self.new_line().is_none() {
                        return Ok(None);
                    }
                }
            }
            command @ (b'd' | b'a' | b'w' | b't') => {
                let value = reader.number();
                if !ignored.delay {
                    match command {
                        b'd' => self.pace = Pace::Ratio(value.unwrap_or(100.0) / 100.0),
                        b'a' => self.pace = value.map_or(Pace::Ratio(1.0), Pace::Fixed),
                        b'w' => self.time += request.interval * value.unwrap_or(100.0) / 100.0,
                        _ => self.time += value.unwrap_or(0.0),
                    }
                }
            }
            b'D' => {
                let time = if reader.peek() == Some(b'$') {
                    reader.position += 1;
                    let label = reader.until(b';');
                    (!label.is_empty())
                        .then(|| context.label_time(&label))
                        .transpose()?
                } else {
                    reader.number()
                };
                if let Some(time) = time.filter(|_| !ignored.delay) {
                    self.reach(time, request.total > 0.0, first);
                }
            }
            // 知らない命令は、引数ごと読み飛ばす。
            _ => {
                reader.until(b';');
            }
        }
        let is_font_changed = !style.has_same_font(&self.style);
        self.style = style;
        if is_font_changed {
            context.font_changed(&mut self.style)?;
        }
        Ok(Some(()))
    }

    fn character(&self, text: Str, length: f64, thickness: f64, size: f64) -> Character {
        Character {
            text,
            is_graph: false,
            along: 0.0,
            across: 0.0,
            length,
            thickness,
            size,
            style: self.style.clone(),
            rubies: Vec::new(),
            link: self.link,
            line: 0,
            time: 0.0,
        }
    }

    /// 命令を解釈せずに、すべての文字を置く。
    fn push_all(&mut self, text: &Str, request: Request, context: &impl Context) -> Result<Option<()>> {
        let mut reader = Reader {
            units: text.units(),
            position: 0,
        };
        while let Some(unit) = reader.next() {
            let fits = if unit == u16::from(b'\n') {
                self.new_line()
            } else {
                self.push(reader.character(unit), request, context)?
            };
            if fits.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(()))
    }

    /// 文字を置く。読みがなの相手が揃うまではためておき、揃ったときの装飾で置く。
    fn push(&mut self, text: Str, request: Request, context: &impl Context) -> Result<Option<()>> {
        self.ruby.parents.push(text);
        if self.ruby.remaining > 0 {
            self.ruby.remaining -= 1;
            return Ok(Some(()));
        }
        let ruby = std::mem::take(&mut self.ruby);
        let size = self.style.size * self.font_scale;
        let mut characters = Vec::with_capacity(ruby.parents.len());
        for text in ruby.parents {
            let length = context.text_length(&text, size, self.options.is_vertical)?;
            characters.push(self.character(text, length, size, size));
        }
        if !ruby.text.is_empty() {
            self.attach_ruby(&ruby.text, &mut characters, context)?;
        }
        let mut characters = characters.into_iter();
        Ok(characters.try_for_each(|character| self.place(character, request)))
    }

    fn attach_ruby(&self, ruby: &Str, parents: &mut [Character], context: &impl Context) -> Result<()> {
        let size = self.style.ruby_size * self.font_scale;
        let is_whole = parents.len() == 1;
        let parts: Vec<Str> = if is_whole {
            vec![ruby.clone()]
        } else {
            let characters = char::decode_utf16(ruby.units().iter().copied());
            characters
                .map(|character| Str::from(character.unwrap_or('\u{fffd}').to_string()))
                .collect()
        };
        let lengths = parts
            .iter()
            .map(|part| context.text_length(part, size, self.options.is_vertical))
            .collect::<Result<Vec<_>>>()?;
        let mut start = 0.0;
        let places: Vec<_> = parents
            .iter()
            .map(|parent| {
                let place = (start, parent.length);
                start += parent.length + self.style.pitch;
                place
            })
            .collect();
        for ((text, length), (parent, along)) in
            parts.into_iter().zip(&lengths).zip(distribute(&lengths, &places))
        {
            parents[parent].rubies.push(Ruby {
                text,
                along,
                length: *length,
                size,
                height: size + self.style.ruby_offset,
                is_whole,
            });
        }
        Ok(())
    }

    fn place(&mut self, mut character: Character, request: Request) -> Option<()> {
        let is_begin = !character.is_graph && contains(&self.options.begin, &character.text);
        let is_end = !character.is_graph && contains(&self.options.end, &character.text);
        let is_line_start = self.line.characters.is_empty();
        let is_first = self.count == 0;
        if is_first && is_begin && request.auto_indent < 0 {
            self.along -= character.length;
        }
        let limit = self.limits().0;
        let overflows = self.along + character.length >= limit;
        let factor = if self.options.scales_time && !character.is_graph && character.size > 0.0 {
            character.length / character.size
        } else {
            1.0
        };
        character.time = self.time;
        self.count += 1;
        self.time += self.pace.apply(request.interval) * factor;
        self.delay = character.time + request.interval * factor;
        if overflows && limit > 0.0 && !self.ignores_limits().0 {
            self.make_room(&character)?;
        }
        character.along = self.along;
        self.along += character.length + self.style.pitch;
        if request.auto_indent != 0 && is_line_start && is_begin {
            self.indent = self.along;
        } else if is_end {
            self.indent = 0.0;
        }
        self.line.add(character);
        Some(())
    }

    /// 次の文字が行の端を越えるときに、はみ出させるか、分けられるところから次の行に送る。
    fn make_room(&mut self, next: &Character) -> Option<()> {
        let following =
            |character: &Character| !character.is_graph && contains(&self.options.following, &character.text);
        if following(next) && self.line.hanging < self.options.hanging {
            self.line.hanging += 1;
            return Some(());
        }
        let placed = &self.line.characters;
        let space = || placed.iter().rposition(|character| character.text.eq_str(" "));
        let start = if let Some(space) = (!self.options.breaks_words).then(space).flatten() {
            space + 1
        } else {
            let end = if following(next) {
                placed.len() - self.line.hanging
            } else {
                placed.len()
            };
            let next = placed.get(end).unwrap_or(next);
            let joins = placed[..end].last().is_some_and(|last| {
                (following(next) && !following(last))
                    || (!last.is_graph && contains(&self.options.leading, &last.text))
            });
            // 行のすべてを送ることはない。
            if joins && end > 1 { end - 1 } else { end }
        };
        let moved = self.line.characters.split_off(start);
        self.finish_line()?;
        for mut character in moved {
            character.along = self.along;
            self.along += character.length + character.style.pitch;
            self.line.add(character);
        }
        Some(())
    }

    /// 置きかけの行があれば改行する。
    pub fn break_line(&mut self) {
        if !self.line.characters.is_empty() {
            self.new_line();
        }
    }

    /// 改行する。もう行が入らなければ `None` を返す。
    fn new_line(&mut self) -> Option<()> {
        self.ruby = PendingRuby::default();
        self.finish_line()
    }

    /// 今の行を、そろえ方に合わせて確定する。
    fn finish_line(&mut self) -> Option<()> {
        let line = std::mem::take(&mut self.line);
        let (length_limit, depth_limit) = self.limits();
        let thickest = line.characters.iter().map(|character| character.thickness);
        let thickness = thickest
            .reduce(f64::max)
            .unwrap_or(self.style.size * self.font_scale)
            .max(self.style.line_size);
        let top = self.across;
        if depth_limit > 0.0 && top + thickness > depth_limit {
            self.is_over = true;
            if !self.ignores_limits().1 {
                return None;
            }
        }
        let align = self.style.align;
        let space = length_limit - (line.end - line.start) - line.trailing_pitch();
        let shift = match align {
            0 => (space / 2.0 - line.start).trunc(),
            1.. => (space - line.start).trunc(),
            _ => 0.0,
        };
        let mut characters = line.characters;
        for character in &mut characters {
            character.line = self.lines.len();
            character.along += shift;
            character.across = if self.options.is_vertical {
                top
            } else {
                top + thickness - character.thickness
            };
        }
        if let Some(first) = characters.first() {
            // 字下げは、全角の空白で表す。
            let blanks = (first.along / first.size).max(0.0) as usize;
            self.plain.extend(std::iter::repeat_n('\u{3000}', blanks));
            let rubies = characters.iter().flat_map(|character| {
                let whole = character.rubies.iter().filter(|ruby| ruby.is_whole);
                whole.map(|ruby| (character.along + ruby.along, ruby.length))
            });
            let (start, end) = rubies.fold(
                (line.start + shift, line.end + shift),
                |(start, end), (left, length)| (start.min(left), end.max(left + length)),
            );
            self.extent = Some(
                self.extent
                    .map_or((start, end), |extent| (extent.0.min(start), extent.1.max(end))),
            );
        }
        for character in &characters {
            self.plain.push_str(&character.text.to_string());
        }
        self.plain.push('\n');
        self.characters.append(&mut characters);
        self.lines.push((top, top + thickness));
        self.across = top + thickness + self.style.line_spacing;
        self.along = self.indent;
        Some(())
    }

    fn bottom(&self) -> f64 {
        self.lines.last().map_or(0.0, |line| line.1)
    }

    /// 最後の行を確定し、全体を上下の指定にそろえる。
    pub fn finish(&mut self) {
        self.break_line();
        self.ruby = PendingRuby::default();
        let bottom = self.bottom();
        let (align, space) = if self.options.is_vertical {
            // 縦書きでは、行の並びも、左右のそろえ方に従う。
            (self.style.align, bottom)
        } else {
            (self.style.vertical_align, self.limits().1 - bottom)
        };
        self.shift = match align {
            0 => (space / 2.0).trunc(),
            1.. => space.trunc(),
            _ => 0.0,
        };
        let rubies = self.characters.iter().flat_map(|character| &character.rubies);
        let ruby_height = rubies.map(|ruby| ruby.height).fold(0.0, f64::max);
        self.depth = (self.shift - ruby_height, self.shift + bottom);
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// 最後の行まで見えるようになる、送る行の数。
    pub fn last_scroll_line(&self) -> usize {
        let limit = self.limits().1;
        let is_enough = |line: &(f64, f64)| self.bottom() - line.0 <= limit;
        self.lines.iter().position(is_enough).unwrap_or(0)
    }

    /// 行の並ぶ向きに余っている長さ。
    pub fn scroll_space(&self) -> f64 {
        if self.options.is_vertical {
            self.depth.1
        } else {
            self.size.1 - self.depth.1
        }
    }

    /// 行の始まる端。行がなければ、全体の下端。
    pub fn line_offset(&self, line: usize) -> f64 {
        if line >= self.lines.len() {
            self.bounds()[3]
        } else if self.options.is_vertical {
            self.size.0
        } else {
            0.0
        }
    }

    pub fn shown_count(&self, elapsed: f64) -> usize {
        self.characters
            .iter()
            .rposition(|character| character.time * self.time_scale <= elapsed)
            .map_or(0, |index| index + 1)
    }

    /// 文字の左と上。縦書きでは、右端と上。
    pub fn position(&self, character: &Character) -> (f64, f64) {
        let across = character.across + self.shift;
        if self.options.is_vertical {
            (self.size.0 - across, character.along)
        } else {
            (character.along, across)
        }
    }

    /// 左、上、右、下。
    pub fn bounds(&self) -> [f64; 4] {
        let (start, end) = self.extent.unwrap_or_default();
        let (top, bottom) = self.depth;
        if self.options.is_vertical {
            let width = self.size.0;
            [width - bottom, start, width - top, end]
        } else {
            [start, top, end, bottom]
        }
    }

    /// リンクの、行ごとの文字。
    pub fn link_lines(&self, link: usize) -> Vec<Vec<&Character>> {
        let linked = self
            .characters
            .iter()
            .filter(|character| character.link == Some(link))
            .collect::<Vec<_>>();
        linked
            .chunk_by(|a, b| a.line == b.line)
            .map(<[_]>::to_vec)
            .collect()
    }
}

impl Line {
    fn add(&mut self, character: Character) {
        let (start, end) = (character.along, character.along + character.length);
        if self.characters.is_empty() && self.end == self.start {
            (self.start, self.end) = (start, end);
        }
        self.start = self.start.min(start);
        self.end = self.end.max(end);
        self.characters.push(character);
    }

    fn trailing_pitch(&self) -> f64 {
        self.characters.last().map_or(0.0, |last| last.style.pitch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 全角を 10、半角を 5 の幅とする。
    struct Fixed;

    impl Context for Fixed {
        fn font_changed(&self, _: &mut Style) -> Result<()> {
            Ok(())
        }
        fn text_length(&self, text: &Str, size: f64, is_vertical: bool) -> Result<f64> {
            let units = text.units().iter();
            Ok(units
                .map(|unit| {
                    if *unit < 0x80 && !is_vertical {
                        size / 2.0
                    } else {
                        size
                    }
                })
                .sum())
        }
        fn graph_size(&self, _: &Str) -> Result<(f64, f64)> {
            Ok((20.0, 20.0))
        }
        fn evaluate(&self, _: &Str) -> Result<Str> {
            Ok("値%n".into())
        }
        fn label_time(&self, _: &Str) -> Result<f64> {
            Ok(500.0)
        }
    }

    fn lay_out_with(text: &str, width: f64, auto_indent: i32, change: impl FnOnce(&mut Layout)) -> Layout {
        let mut layout = Layout {
            size: (width, 100.0),
            ..Layout::default()
        };
        (layout.default.size, layout.default.ruby_size) = (10.0, 4.0);
        (layout.default.line_size, layout.default.line_spacing) = (10.0, 2.0);
        layout.options.following = "。」".into();
        layout.options.leading = "「".into();
        layout.options.begin = "「".into();
        layout.options.end = "」".into();
        change(&mut layout);
        layout.clear();
        let request = Request {
            auto_indent,
            interval: 10.0,
            total: 0.0,
        };
        layout.render(&text.into(), request, &Fixed).unwrap();
        layout.finish();
        layout
    }

    fn lay_out(text: &str, width: f64, auto_indent: i32) -> Layout {
        lay_out_with(text, width, auto_indent, |_| ())
    }

    fn lines(text: &str) -> String {
        lay_out(text, 35.0, 0).plain.trim_end().replace('\n', "/")
    }

    #[test]
    fn wraps_with_line_rules() {
        assert_eq!(lines("あいうえお"), "あいう/えお");
        assert_eq!(lines("あいう。え"), "あい/う。え");
        assert_eq!(lines("あい「う"), "あい/「う");
        assert_eq!(lines("ab\\ncd"), "ab/cd");
    }

    #[test]
    fn keeps_words_together_when_asked() {
        let wrap = |breaks_words| {
            let layout = lay_out_with("ab cdefg", 35.0, 0, |layout| {
                layout.options.breaks_words = breaks_words
            });
            layout.plain
        };
        assert_eq!(
            (wrap(false), wrap(true)),
            ("ab \ncdefg\n".into(), "ab cde\nfg\n".into())
        );
    }

    #[test]
    fn hangs_closing_marks() {
        let layout = lay_out_with("あいう。え", 35.0, 0, |layout| layout.options.hanging = 1);
        assert_eq!(layout.plain, "あいう。\nえ\n");
    }

    #[test]
    fn indents_after_opening_bracket() {
        let layout = lay_out("「あいう」え", 35.0, 1);
        assert_eq!(
            (layout.characters[0].along, layout.characters[3].along),
            (0.0, 10.0)
        );
        assert_eq!(lay_out("「あ", 35.0, -1).characters[1].along, 0.0);
    }

    #[test]
    fn applies_commands() {
        let layout = lay_out("%200;大%r小%z無;[るび]親字#ff0000;赤$x;\\k&g;%D$l;終", 1000.0, 0);
        assert_eq!(layout.plain, "大小親字赤値%ng終\n");
        let sizes: Vec<_> = layout
            .characters
            .iter()
            .map(|character| character.size as i32)
            .collect();
        assert_eq!(sizes, [20, 10, 10, 10, 10, 10, 10, 10, 20, 10]);
        assert_eq!(layout.characters[1].across, 10.0);
        assert_eq!(layout.characters[2].rubies[0].text.to_string(), "るび");
        assert_eq!(layout.characters[4].style.color, 0xffff_0000);
        assert_eq!(layout.key_waits[0].position, 8);
        let shown = [20.0, 499.0, 500.0].map(|time| layout.shown_count(time));
        assert_eq!(shown, [3, 9, 10]);
    }

    #[test]
    fn divides_ruby_among_characters() {
        let layout = lay_out("[るび,1]親%B字", 1000.0, 0);
        let rubies: Vec<_> = layout
            .characters
            .iter()
            .map(|character| (character.size, character.rubies[0].text.to_string()))
            .collect();
        // 装飾は、読みの相手が揃ったときのもの。
        let size = layout.default.big_size;
        assert_eq!(rubies, [(size, "る".into()), (size, "び".into())]);
    }

    #[test]
    fn stops_when_too_many_lines() {
        let text = "あ\nい\nう\nえ\nお\nか\nき\nく\nけ\nこ";
        let layout = lay_out(text, 0.0, 0);
        assert_eq!(
            (layout.is_over, layout.line_count(), layout.characters.len()),
            (true, 8, 8)
        );
        let layout = lay_out_with(text, 0.0, 0, |layout| layout.options.ignored.over = true);
        assert_eq!((layout.is_over, layout.line_count()), (true, 10));
    }

    #[test]
    fn centers_vertically_when_finished() {
        let layout = lay_out_with("あい\nう", 35.0, 0, |layout| layout.default.vertical_align = 0);
        // 高さ 100 の中に、2 行と行間で 22。
        assert_eq!(layout.bounds(), [0.0, 39.0, 20.0, 61.0]);
        assert_eq!(layout.position(&layout.characters[2]), (0.0, 51.0));
    }

    #[test]
    fn stacks_vertical_lines_from_the_right() {
        let layout = lay_out_with("aい\nう", 200.0, 0, |layout| layout.options.is_vertical = true);
        let places: Vec<_> = layout
            .characters
            .iter()
            .map(|character| layout.position(character))
            .collect();
        assert_eq!(places, [(200.0, 0.0), (200.0, 10.0), (188.0, 0.0)]);
    }

    #[test]
    fn ignores_requested_commands() {
        let layout = lay_out_with("%B#ff0000;大%S小%;", 1000.0, 0, |layout| {
            (layout.options.ignored.size, layout.options.ignored.color) = (true, true);
        });
        let is_plain = |character: &Character| character.size == 10.0 && character.style.color == 0xffff_ffff;
        assert!(layout.characters.iter().all(is_plain));
    }
}
