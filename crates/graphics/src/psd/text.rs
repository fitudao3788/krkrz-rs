//! 文字レイヤーの本文と書式。字形は描き直さない。

use std::io;

use super::{
    Psd,
    descriptor::{Descriptor, Item},
    engine_data::{Node, encode_text},
    layer::Layer,
    reader::Reader,
};
use crate::Rect;

const KEY: &[u8; 4] = b"TySh";
/// 版、変形、本文の版が並ぶ、先頭の部分の長さ。
const HEAD: usize = 56;
/// 変形の始まる場所。
const TRANSFORM: usize = 2;
const PARAGRAPH_END: u16 = 0x0d;

const NOT_TEXT: &str = "layer is not a text layer (no TySh block)";
const TOO_SHORT: &str = "TySh block too short";
const NO_ENGINE: &str = "text layer has no EngineData";
const FAILED: &str = "text layer edit failed";

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Debug, Default)]
pub struct TextInfo {
    pub text: String,
    pub is_vertical: bool,
    pub transform: [f64; 6],
    pub runs: Vec<TextRun>,
    pub paragraphs: Vec<Paragraph>,
}

/// 同じ書式の続く範囲。
#[derive(Clone, Debug, Default)]
pub struct TextRun {
    /// UTF-16 での長さ。
    pub length: i32,
    pub font: String,
    pub size: f64,
    /// 赤、緑、青、不透明度。
    pub color: Option<[f64; 4]>,
    pub tracking: i32,
    pub kerning: i32,
    pub has_auto_kerning: bool,
    pub is_bold: bool,
    pub is_italic: bool,
    pub is_underlined: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Paragraph {
    pub length: i32,
    /// 0 は左、1 は右、2 は中央。
    pub justification: i32,
}

/// 範囲の書式の変更。ないものは、元のまま。
#[derive(Clone, Debug, Default)]
pub struct RunEdit {
    pub length: i32,
    pub font: Option<String>,
    pub size: Option<f64>,
    pub color: Option<[f64; 4]>,
    pub tracking: Option<i32>,
    pub kerning: Option<i32>,
    pub is_bold: Option<bool>,
    pub is_italic: Option<bool>,
    pub is_underlined: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ParagraphEdit {
    pub length: i32,
    pub justification: Option<i32>,
}

/// 番号の順に並んだ書体の名前。
fn fonts(root: &Node) -> Vec<String> {
    let fonts = root
        .find(&["ResourceDict", "FontSet"])
        .map_or(&[][..], Node::items);
    let name = |font: &Node| font.get("Name").map(Node::text).unwrap_or_default();
    fonts.iter().map(name).collect()
}

fn color(style: &Node) -> Option<[f64; 4]> {
    let values = style.find(&["FillColor", "Values"])?.items();
    let part = |index: usize| values.get(index)?.number();
    Some([part(1)?, part(2)?, part(3)?, part(0)?])
}

impl TextInfo {
    /// 先頭の段落のそろえ方。
    pub fn justification(&self) -> i32 {
        self.paragraphs
            .first()
            .map_or(0, |paragraph| paragraph.justification)
    }

    pub(super) fn read(content: &[u8], dpi: f64) -> io::Result<Self> {
        let mut reader = Reader::new(content);
        reader.take(TRANSFORM)?;
        let mut transform = [0.0; 6];
        for value in &mut transform {
            *value = reader.double()?;
        }
        reader.take(HEAD - TRANSFORM - 6 * 8)?;
        let info = Descriptor::read(&mut reader)?;
        let mut text = Self {
            text: info.text("Txt "),
            is_vertical: info.choice("Ornt") == b"Vrtc",
            transform,
            ..Self::default()
        };
        if let Some(Item::Raw(engine)) = info.get("EngineData")
            && let Some(root) = Node::read(engine)
        {
            text.read_styles(&root, dpi);
        }
        Ok(text)
    }

    fn read_styles(&mut self, root: &Node, dpi: f64) {
        let Some(engine) = root.get("EngineDict") else {
            return;
        };
        if let Some(text @ Node::Text(_)) = engine.find(&["Editor", "Text"]) {
            self.text = text.text();
        }
        let first = |set: &str| root.find(&["ResourceDict", set])?.items().first();
        let sheet = first("StyleSheetSet");
        let common = sheet.and_then(|sheet| {
            let data = sheet.get("StyleSheetData");
            data.or_else(|| sheet.find(&["StyleSheet", "StyleSheetData"]))
        });
        let fonts = fonts(root);
        for (length, run) in runs(engine, "StyleRun") {
            let own = run.find(&["StyleSheet", "StyleSheetData"]);
            let own_value = |name: &str| own.and_then(|own| own.get(name));
            let value = |name: &str| own_value(name).or_else(|| common?.get(name));
            let int = |node: Option<&Node>| node.and_then(Node::number).unwrap_or(0.0) as i32;
            let flag = |name: &str| own_value(name).and_then(Node::flag).unwrap_or(false);
            let font = value("Font").and_then(Node::number);
            let size = own_value("FontSize").and_then(Node::number);
            // 共通の書式の大きさは、ポイントで書かれている。
            let common_size = || Some(common?.get("FontSize")?.number()? * dpi / 72.0);
            self.runs.push(TextRun {
                length,
                font: font
                    .and_then(|font| fonts.get(font as usize).cloned())
                    .unwrap_or_default(),
                size: size.or_else(common_size).unwrap_or(0.0),
                color: own.and_then(color).or_else(|| common.and_then(color)),
                tracking: int(value("Tracking")),
                kerning: int(own_value("Kerning")),
                has_auto_kerning: flag("AutoKerning"),
                is_bold: flag("FauxBold"),
                is_italic: flag("FauxItalic"),
                is_underlined: flag("Underline"),
            });
        }
        let common = first("ParagraphSheetSet").and_then(|sheet| sheet.get("Properties"));
        for (length, run) in runs(engine, "ParagraphRun") {
            let own = run.find(&["ParagraphSheet", "Properties", "Justification"]);
            let value = own
                .or_else(|| common?.get("Justification"))
                .and_then(Node::number);
            self.paragraphs.push(Paragraph {
                length,
                justification: value.unwrap_or(0.0) as i32,
            });
        }
    }
}

/// `name` にある範囲の、長さと書式。
fn runs<'a>(engine: &'a Node, name: &str) -> impl Iterator<Item = (i32, &'a Node)> {
    let items = |list: &str| engine.find(&[name, list]).map_or(&[][..], Node::items);
    let lengths = items("RunLengthArray");
    items("RunArray").iter().enumerate().map(|(index, run)| {
        let length = lengths.get(index).and_then(Node::number);
        (length.unwrap_or(0.0) as i32, run)
    })
}

/// 長さの合計を `total` に合わせる。残したものの番号と長さを返す。
fn fit(lengths: impl Iterator<Item = i32>, total: i32) -> Vec<(Option<usize>, i32)> {
    let mut fitted = Vec::new();
    let mut rest = total;
    for (index, length) in lengths.enumerate() {
        let length = length.min(rest);
        if length > 0 {
            fitted.push((Some(index), length));
            rest -= length;
        }
    }
    match fitted.last_mut() {
        Some((_, last)) => *last += rest,
        None => fitted.push((None, total)),
    }
    fitted
}

/// 先頭の書式を手本にして、範囲の数を合わせる。
fn resize(items: &mut Vec<Node>, count: usize, model: Option<Node>) {
    if let Some(model) = model {
        items.resize(count, model);
    }
}

/// 範囲を並べ直す。
fn rebuild(
    engine: &mut Node,
    name: &str,
    fitted: &[(Option<usize>, i32)],
    mut apply: impl FnMut(&mut Node, usize),
) {
    let Some(run) = engine.get_mut(name) else {
        return;
    };
    if let Some(items) = run.get_mut("RunArray").and_then(Node::items_mut) {
        let model = items.first().cloned();
        resize(items, fitted.len(), model);
        for (item, (index, _)) in items.iter_mut().zip(fitted) {
            if let Some(index) = index {
                apply(item, *index);
            }
        }
    }
    if let Some(lengths) = run.get_mut("RunLengthArray").and_then(Node::items_mut) {
        *lengths = fitted.iter().map(|(_, length)| (*length).into()).collect();
    }
}

/// 書体の番号。文書になければ加える。
fn font_index(root: &mut Node, name: &str) -> Option<i32> {
    let known = fonts(root).iter().position(|known| known == name);
    let fonts = root.find_mut(&["ResourceDict", "FontSet"])?.items_mut()?;
    let index = known.or_else(|| {
        let mut font = fonts.first()?.clone();
        let units: Vec<u16> = name.encode_utf16().collect();
        font.set("Name", Node::Text(encode_text(&units)));
        fonts.push(font);
        Some(fonts.len() - 1)
    });
    index.map(|index| index as i32)
}

impl RunEdit {
    fn changes_style(&self) -> bool {
        self.font.is_some()
            || self.size.is_some()
            || self.color.is_some()
            || self.tracking.or(self.kerning).is_some()
            || self.is_bold.or(self.is_italic).or(self.is_underlined).is_some()
    }

    /// 範囲の書式を書き換える。`font` は書体の番号。
    fn apply(&self, run: &mut Node, font: Option<i32>) -> Option<()> {
        let style = run.find_mut(&["StyleSheet", "StyleSheetData"])?;
        let mut set = |name: &str, value: Option<Node>| {
            if let Some(value) = value {
                style.set(name, value);
            }
        };
        set("Font", font.map(Node::from));
        set("FontSize", self.size.map(Node::from));
        set("Tracking", self.tracking.map(Node::from));
        set("Kerning", self.kerning.map(Node::from));
        set("FauxBold", self.is_bold.map(Node::from));
        set("FauxItalic", self.is_italic.map(Node::from));
        set("Underline", self.is_underlined.map(Node::from));
        if let Some([red, green, blue, alpha]) = self.color {
            let values = Node::Array([alpha, red, green, blue].map(Node::from).into());
            match style.get_mut("FillColor") {
                Some(color @ Node::Dictionary(_)) => color.set("Values", values),
                _ => {
                    let color = vec![("Type".into(), 1.into()), ("Values".into(), values)];
                    style.set("FillColor", Node::Dictionary(color));
                }
            }
        }
        Some(())
    }
}

/// 文書全体の文字の情報で、1 つの本文を表すもの。
fn is_story(node: &Node) -> bool {
    let has_runs = |name: &str| {
        let runs = node.find(&[name, "0"]).map_or(&[][..], Node::items);
        !runs.is_empty() && runs.iter().all(|run| run.get("1").is_some())
    };
    matches!(node.get("0"), Some(Node::Text(_))) && has_runs("5") && has_runs("6")
}

fn collect_stories<'a>(node: &'a mut Node, stories: &mut Vec<&'a mut Node>) {
    if is_story(node) {
        stories.push(node);
        return;
    }
    match node {
        Node::Dictionary(members) => {
            members
                .iter_mut()
                .for_each(|(_, value)| collect_stories(value, stories));
        }
        Node::Array(items) => items.iter_mut().for_each(|item| collect_stories(item, stories)),
        _ => {}
    }
}

/// 文書全体の文字の情報に、本文の変更を合わせる。
fn sync_story(
    bytes: &[u8],
    index: usize,
    text: &[u16],
    paragraphs: &[ParagraphEdit],
    runs: &[RunEdit],
) -> Option<Vec<u8>> {
    let mut root = Node::read_bare(bytes)?;
    let mut stories = Vec::new();
    collect_stories(&mut root, &mut stories);
    let story = stories.into_iter().nth(index)?;
    story.set("0", Node::Text(encode_text(text)));
    let total = text.len() as i32;
    let paragraphs = fit(paragraphs.iter().map(|paragraph| paragraph.length), total);
    let runs = fit(runs.iter().map(|run| run.length), total);
    for (name, lengths) in [("5", paragraphs), ("6", runs)] {
        let items = story.find_mut(&[name, "0"])?.items_mut()?;
        let model = items.last().cloned();
        resize(items, lengths.len(), model);
        for (item, (_, length)) in items.iter_mut().zip(lengths) {
            item.set("1", length);
        }
    }
    Some(root.write_bare())
}

fn sides(area: &Descriptor) -> Option<[f64; 4]> {
    let [left, top, right, bottom] = ["Left", "Top ", "Rght", "Btom"].map(|side| area.number(side));
    Some([left?, top?, right?, bottom?])
}

fn set_sides(area: &mut Descriptor, sides: [f64; 4]) -> bool {
    ["Left", "Top ", "Rght", "Btom"]
        .into_iter()
        .zip(sides)
        .all(|(side, value)| match area.get_mut(side) {
            Some(Item::Real(known) | Item::Measure(_, known)) => {
                *known = value;
                true
            }
            _ => false,
        })
}

impl Layer {
    /// 本文の情報を、変形などの先頭の部分、値、残りに分ける。
    fn text_parts(&self) -> Result<([u8; HEAD], Descriptor, &[u8])> {
        let content = &self.block(KEY).ok_or(NOT_TEXT)?.content;
        let (head, rest) = content.split_first_chunk().ok_or(TOO_SHORT)?;
        let mut reader = Reader::new(rest);
        let info = Descriptor::read(&mut reader).map_err(|_| FAILED)?;
        Ok((*head, info, reader.rest()))
    }

    fn engine_data(&self) -> Result<Node> {
        let (_, info, _) = self.text_parts()?;
        let Some(Item::Raw(engine)) = info.get("EngineData") else {
            return Err(NO_ENGINE);
        };
        Node::read(engine).ok_or(FAILED)
    }

    pub fn fonts(&self) -> Result<Vec<String>> {
        self.engine_data().map(|root| fonts(&root))
    }

    /// 本文を流し込む枠の、左、上、右、下。
    pub fn text_bounds(&self) -> Result<[f64; 4]> {
        let (_, info, _) = self.text_parts()?;
        let bounds = info.child("bounds").ok_or("text layer has no bounds")?;
        sides(bounds).ok_or("could not read the bounds values")
    }

    pub fn text_transform(&self) -> Result<[f64; 6]> {
        let (head, ..) = self.text_parts()?;
        let (values, _) = head[TRANSFORM..].as_chunks();
        Ok(std::array::from_fn(|index| f64::from_be_bytes(values[index])))
    }
}

impl Psd {
    fn text_layer(&mut self, index: usize) -> Result<&mut Layer> {
        self.layers.get_mut(index).ok_or("layer index out of range")
    }

    fn edit_text(
        &mut self,
        index: usize,
        change: impl FnOnce(&mut [u8; HEAD], &mut Descriptor) -> Result<()>,
    ) -> Result<()> {
        let dpi = self.resolution.0;
        let layer = self.text_layer(index)?;
        let (mut head, mut info, rest) = layer.text_parts()?;
        change(&mut head, &mut info)?;
        let mut content = head.to_vec();
        info.write(&mut content);
        content.extend(rest);
        layer.text = TextInfo::read(&content, dpi).ok();
        layer.set_block(KEY, content);
        self.is_edited = true;
        Ok(())
    }

    fn edit_engine_data(
        &mut self,
        index: usize,
        text: Option<&[u16]>,
        change: impl FnOnce(&mut Node) -> Option<()>,
    ) -> Result<()> {
        self.edit_text(index, |_, info| {
            let Some(Item::Raw(engine)) = info.get_mut("EngineData") else {
                return Err(NO_ENGINE);
            };
            let mut root = Node::read(engine).ok_or(FAILED)?;
            change(&mut root).ok_or(FAILED)?;
            *engine = root.write();
            if let (Some(text), Some(Item::Text(known))) = (text, info.get_mut("Txt ")) {
                *known = text.into();
            }
            Ok(())
        })
    }

    /// 文書全体の文字の情報は、合わせられない変更をしたら取り除く。残すと、元の書式に戻される。
    fn drop_stories(&mut self) {
        self.set_document_block(b"Txt2", None);
    }

    pub fn set_text_transform(&mut self, index: usize, transform: [f64; 6]) -> Result<()> {
        self.edit_text(index, |head, _| {
            for (place, value) in head[TRANSFORM..].as_chunks_mut().0.iter_mut().zip(transform) {
                *place = value.to_be_bytes();
            }
            Ok(())
        })?;
        self.drop_stories();
        Ok(())
    }

    /// 変形と一緒に、描いてある画素とマスクも動かす。
    pub fn move_text(&mut self, index: usize, offset: (f64, f64)) -> Result<()> {
        let mut transform = self.text_layer(index)?.text_transform()?;
        transform[4] += offset.0;
        transform[5] += offset.1;
        self.set_text_transform(index, transform)?;
        let (x, y) = (offset.0.round() as i32, offset.1.round() as i32);
        let shift = |area: Rect| Rect {
            left: area.left + x,
            top: area.top + y,
            right: area.right + x,
            bottom: area.bottom + y,
        };
        let layer = self.text_layer(index)?;
        layer.area = shift(layer.area);
        if layer.mask.is_some() {
            layer.edit_mask(|mask| {
                mask.area = shift(mask.area);
                if let Some(real) = &mut mask.real {
                    real.area = shift(real.area);
                }
            });
        }
        Ok(())
    }

    pub fn set_text_bounds(&mut self, index: usize, bounds: [f64; 4]) -> Result<()> {
        self.edit_text(index, |_, info| {
            let is_set = |info: &mut Descriptor, name: &str, bounds| match info.get_mut(name) {
                Some(Item::Descriptor(_, area)) => set_sides(area, bounds),
                _ => false,
            };
            if !is_set(info, "bounds", bounds) {
                return Err(FAILED);
            }
            // 字を囲む範囲は、枠からはみ出さないようにする。
            if let Some([left, top, right, bottom]) = info.child("boundingBox").and_then(sides) {
                let inside = [
                    left.max(bounds[0]),
                    top.max(bounds[1]),
                    right.min(bounds[2]),
                    bottom.min(bounds[3]),
                ];
                is_set(info, "boundingBox", inside);
            }
            Ok(())
        })?;
        self.drop_stories();
        Ok(())
    }

    /// 本文と、書式の範囲を差し替える。範囲がなければ、先頭の書式にそろえる。
    pub fn set_text(
        &mut self,
        index: usize,
        text: &str,
        runs: &[RunEdit],
        paragraphs: &[ParagraphEdit],
    ) -> Result<()> {
        let written: Vec<u16> = text.encode_utf16().collect();
        let mut units = written.clone();
        if units.last() != Some(&PARAGRAPH_END) {
            units.push(PARAGRAPH_END);
        }
        let total = units.len() as i32;
        self.edit_engine_data(index, Some(&written), |root| {
            let mut add_font =
                |run: &RunEdit| font_index(root, run.font.as_deref().filter(|font| !font.is_empty())?);
            let fonts: Vec<Option<i32>> = runs.iter().map(&mut add_font).collect();
            let engine = root.get_mut("EngineDict")?;
            if let Some(known @ Node::Text(_)) = engine.find_mut(&["Editor", "Text"]) {
                *known = Node::Text(encode_text(&units));
            }
            let fitted = fit(runs.iter().map(|run| run.length), total);
            rebuild(engine, "StyleRun", &fitted, |run, index| {
                runs[index].apply(run, fonts[index]);
            });
            let fitted = fit(paragraphs.iter().map(|paragraph| paragraph.length), total);
            rebuild(engine, "ParagraphRun", &fitted, |run, index| {
                justify(run, paragraphs[index].justification);
            });
            Some(())
        })?;
        let changes_style = runs.iter().any(RunEdit::changes_style)
            || paragraphs
                .iter()
                .any(|paragraph| paragraph.justification.is_some());
        let stories = self.document_block(b"Txt2").filter(|_| !changes_style);
        let synced = stories.and_then(|stories| {
            let (_, info, _) = self.layers[index].text_parts().ok()?;
            let story = info.integer("TextIndex")?.try_into().ok()?;
            sync_story(stories, story, &units, paragraphs, runs)
        });
        self.set_document_block(b"Txt2", synced);
        Ok(())
    }

    pub fn set_run_style(&mut self, index: usize, run: usize, edit: &RunEdit) -> Result<()> {
        self.edit_engine_data(index, None, |root| {
            let path = ["EngineDict", "StyleRun", "RunArray"];
            root.find(&path)?.items().get(run)?;
            let name = edit.font.as_deref().filter(|font| !font.is_empty());
            let font = name.and_then(|name| font_index(root, name));
            let run = root.find_mut(&path)?.items_mut()?.get_mut(run)?;
            edit.apply(run, font)
        })?;
        self.drop_stories();
        Ok(())
    }

    /// `paragraph` がなければ、すべての段落の行をそろえる。
    pub fn set_justification(
        &mut self,
        index: usize,
        justification: i32,
        paragraph: Option<usize>,
    ) -> Result<()> {
        self.edit_engine_data(index, None, |root| {
            let runs = root
                .find_mut(&["EngineDict", "ParagraphRun", "RunArray"])?
                .items_mut()?;
            let mut has_changed = false;
            for (place, run) in runs.iter_mut().enumerate() {
                if paragraph.is_none_or(|paragraph| paragraph == place) {
                    has_changed |= justify(run, Some(justification)).is_some();
                }
            }
            has_changed.then_some(())
        })?;
        self.drop_stories();
        Ok(())
    }
}

fn justify(run: &mut Node, justification: Option<i32>) -> Option<()> {
    let properties = run.find_mut(&["ParagraphSheet", "Properties"])?;
    properties.set("Justification", justification?);
    Some(())
}
