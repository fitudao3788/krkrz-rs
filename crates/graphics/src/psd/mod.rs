//! Photoshop の画像 (PSD と PSB)。画素は、使うときに展開する。

mod block;
mod chunk;
pub mod composite;
mod descriptor;
mod edit;
mod engine_data;
mod layer;
pub mod path;
mod planes;
mod reader;
mod resources;
mod save;
pub mod shape;
mod text;
mod writer;

use std::{io, sync::Arc};

pub use block::Block;
use chunk::Chunk;
pub use descriptor::{Descriptor, Item, Key};
use layer::{ALPHA, Channel, MASK, REAL_MASK};
pub use layer::{Layer, LayerKind, LayerMask, LayerState, MaskStrength, RealMask};
use planes::{Plane, Shape, to_pixels};
use reader::Reader;
pub use resources::{Comp, Guides, Slice, Slices};
pub use text::{Paragraph, ParagraphEdit, RunEdit, TextInfo, TextRun};
use writer::Writer;

use crate::{Bitmap, Rect, load::invalid};

/// 大きさの上限。
const MAX_SIDE: i32 = 300_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    Bitmap = 0,
    Grayscale = 1,
    Indexed = 2,
    Rgb = 3,
    Cmyk = 4,
    MultiChannel = 7,
    Duotone = 8,
    Lab = 9,
}

impl ColorMode {
    fn new(mode: u16) -> io::Result<Self> {
        Ok(match mode {
            0 => Self::Bitmap,
            1 => Self::Grayscale,
            2 => Self::Indexed,
            3 => Self::Rgb,
            4 => Self::Cmyk,
            7 => Self::MultiChannel,
            8 => Self::Duotone,
            9 => Self::Lab,
            _ => return Err(invalid(format!("色の種類 {mode} が不明です"))),
        })
    }

    /// 色を表す成分の数。
    fn colors(self) -> usize {
        match self {
            Self::Rgb | Self::Lab => 3,
            Self::Cmyk => 4,
            _ => 1,
        }
    }
}

/// レイヤーの何を取り出すか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// マスクを掛けた画像。
    Masked,
    Image,
    Mask,
}

#[derive(Clone, Debug)]
struct Resource {
    signature: [u8; 4],
    id: u16,
    name: Vec<u8>,
    content: Chunk,
}

/// 文書に付く付加情報の間隔。
const DOCUMENT_UNIT: usize = 4;
/// レイヤーに付く付加情報の間隔。
const LAYER_UNIT: usize = 2;

#[derive(Clone)]
pub struct Psd {
    source: Arc<Vec<u8>>,
    /// 読んだ後に書き換えたか。
    is_edited: bool,
    pub width: i32,
    pub height: i32,
    pub channels: u16,
    pub depth: u16,
    pub mode: ColorMode,
    /// 横と縦の解像度。
    pub resolution: (f64, f64),
    pub has_merged_alpha: bool,
    /// 下にあるものから順に並ぶ。
    pub layers: Vec<Layer>,
    pub last_comp: i64,
    pub comps: Vec<Comp>,
    pub slices: Option<Slices>,
    pub guides: Option<Guides>,
    is_large: bool,
    resources: Vec<Resource>,
    pub palette: Vec<u8>,
    /// レイヤーの一覧が付加情報にあるときの、その名前と、本来の場所の中身。
    detached_layers: Option<([u8; 4], Chunk)>,
    pub global_mask: Option<Chunk>,
    blocks: Vec<Block>,
    /// 付加情報の後ろに残ったもの。
    rest: Chunk,
    /// 合成済みの画像。
    merged: Chunk,
}

fn area(reader: &mut Reader) -> io::Result<Rect> {
    let [top, left, bottom, right] = [reader.int()?, reader.int()?, reader.int()?, reader.int()?];
    Ok(Rect {
        left,
        top,
        right,
        bottom,
    })
}

fn write_area(out: &mut Vec<u8>, area: Rect) {
    for side in [area.top, area.left, area.bottom, area.right] {
        out.int(side);
    }
}

fn side(length: i32) -> io::Result<usize> {
    if (0..=MAX_SIDE).contains(&length) {
        Ok(length as usize)
    } else {
        Err(invalid("PSD の大きさが不正です"))
    }
}

impl Psd {
    pub fn new(bytes: Vec<u8>) -> io::Result<Self> {
        let source = Arc::new(bytes);
        let mut reader = Reader::new(&source);
        if reader.take(4)? != b"8BPS" {
            return Err(invalid("PSD ではありません"));
        }
        let is_large = match reader.short()? {
            1 => false,
            2 => true,
            version => return Err(invalid(format!("PSD の版 {version} が不明です"))),
        };
        reader.take(6)?;
        let channels = reader.short()?;
        let (height, width) = (reader.int()?, reader.int()?);
        side(height)?;
        side(width)?;
        let depth = reader.short()?;
        let mode = ColorMode::new(reader.short()?)?;
        let length = reader.length(false)?;
        let palette = reader.take(length)?.to_vec();
        let mut psd = Self {
            source: Arc::clone(&source),
            channels,
            depth,
            mode,
            is_large,
            palette,
            ..Self::empty(width, height)
        };
        let length = reader.length(false)?;
        psd.read_resources(reader.section(length)?)?;
        let length = reader.length(is_large)?;
        psd.read_layers(reader.section(length)?)?;
        psd.merged = psd.rest_of(&reader);
        Ok(psd)
    }

    fn empty(width: i32, height: i32) -> Self {
        Self {
            source: Arc::default(),
            is_edited: false,
            width,
            height,
            channels: 3,
            depth: 8,
            mode: ColorMode::Rgb,
            resolution: (72.0, 72.0),
            has_merged_alpha: false,
            layers: Vec::new(),
            last_comp: -1,
            comps: Vec::new(),
            slices: None,
            guides: None,
            is_large: false,
            resources: Vec::new(),
            palette: Vec::new(),
            detached_layers: None,
            global_mask: None,
            blocks: Vec::new(),
            rest: Chunk::default(),
            merged: Chunk::default(),
        }
    }

    fn rest_of(&self, reader: &Reader) -> Chunk {
        Chunk::new(&self.source, reader.place()..reader.place() + reader.rest().len())
    }

    fn take(&self, reader: &mut Reader, length: usize) -> io::Result<Chunk> {
        reader.section(length).map(|section| self.rest_of(&section))
    }

    pub fn resource_ids(&self) -> impl Iterator<Item = u16> {
        self.resources.iter().map(|resource| resource.id)
    }

    /// 付加情報の中身。
    pub fn resource(&self, id: u16) -> Option<&[u8]> {
        let resource = self.resources.iter().find(|resource| resource.id == id)?;
        Some(&resource.content)
    }

    fn read_resources(&mut self, mut reader: Reader) -> io::Result<()> {
        while !reader.rest().is_empty() {
            let (signature, id) = (reader.array()?, reader.short()?);
            let name = reader.short_text(2)?.into();
            let length = reader.length(false)?;
            let content = reader.section(length)?;
            self.resources.push(Resource {
                signature,
                id,
                name,
                content: self.rest_of(&content),
            });
            if length % 2 == 1 {
                // 最後のものは、そろえていないことがある。
                let _ = reader.byte();
            }
            // 画像を読むのには要らないので、壊れていても続ける。
            let _ = self.read_resource(id, content);
        }
        Ok(())
    }

    fn read_layers(&mut self, mut reader: Reader) -> io::Result<()> {
        if reader.rest().is_empty() {
            return Ok(());
        }
        let length = reader.length(self.is_large)?;
        let list = reader.section(length)?;
        if reader.rest().len() >= 4 {
            let mut ahead = reader;
            let length = ahead.length(false)?;
            if let Ok(mask) = self.take(&mut ahead, length) {
                self.global_mask = Some(mask);
                reader = ahead;
            }
        }
        let source = Arc::clone(&self.source);
        self.blocks = Block::read_all(&mut reader, &source, self.is_large, DOCUMENT_UNIT);
        self.rest = self.rest_of(&reader);
        if length > 0 {
            return self.read_layer_list(list);
        }
        // 16 ビットと 32 ビットの画像では、レイヤーは付加情報の中にある。
        let mut blocks = self.blocks.iter();
        let Some(block) = blocks.find(|block| matches!(&block.key, b"Lr16" | b"Lr32" | b"Layr")) else {
            return Ok(());
        };
        self.detached_layers = Some((block.key, self.rest_of(&list)));
        let (start, length) = (block.content.start(), block.content.len());
        let mut reader = Reader::new(&source);
        reader.take(start)?;
        self.read_layer_list(reader.section(length)?)
    }

    fn read_layer_list(&mut self, mut reader: Reader) -> io::Result<()> {
        let count = reader.short()? as i16;
        self.has_merged_alpha = count < 0;
        let mut lengths = Vec::new();
        for _ in 0..count.unsigned_abs() {
            let layer = self.read_layer(&mut reader, &mut lengths)?;
            self.layers.push(layer);
        }
        // 画素は、すべてのレイヤーの情報の後に続く。
        let source = Arc::clone(&self.source);
        let channels = self.layers.iter_mut().flat_map(|layer| &mut layer.channels);
        for (channel, length) in channels.zip(lengths) {
            let start = reader.place();
            reader.take(length)?;
            channel.content = Chunk::new(&source, start..start + length);
        }
        self.link_folders();
        Ok(())
    }

    /// レイヤーの並びから、入っているフォルダーを決める。
    fn link_folders(&mut self) {
        let mut folders = Vec::new();
        for (index, layer) in self.layers.iter_mut().enumerate().rev() {
            layer.parent = folders.last().copied();
            match layer.kind {
                LayerKind::Hidden => {
                    folders.pop();
                }
                LayerKind::Folder => folders.push(index),
                _ => {}
            }
        }
    }

    fn read_layer(&self, reader: &mut Reader, lengths: &mut Vec<usize>) -> io::Result<Layer> {
        let mut layer = Layer {
            area: area(reader)?,
            id: -1,
            fill_opacity: 255,
            ..Layer::default()
        };
        for _ in 0..reader.short()? {
            layer.channels.push(Channel {
                id: reader.short()? as i16,
                content: Chunk::default(),
            });
            lengths.push(reader.length(self.is_large)?);
        }
        reader.take(4)?;
        layer.recorded_blend = reader.array()?;
        layer.blend = layer.recorded_blend;
        let [opacity, clipping, flags, _] = reader.array()?;
        (layer.opacity, layer.is_clipped, layer.flags) = (opacity, clipping != 0, flags);
        let length = reader.length(false)?;
        let mut extra = reader.section(length)?;
        let length = extra.length(false)?;
        layer.mask_bytes = self.take(&mut extra, length)?;
        layer.mask = LayerMask::read(&layer.mask_bytes)?;
        let length = extra.length(false)?;
        layer.range_bytes = self.take(&mut extra, length)?;
        layer.raw_name = extra.short_text(4)?.into();
        layer.blocks = Block::read_all(&mut extra, &self.source, self.is_large, LAYER_UNIT);
        layer.rest = self.rest_of(&extra);
        layer.interpret(self.resolution.0);
        Ok(layer)
    }

    /// 番号の付いていないレイヤーに、`base` とほかの番号より大きい番号を付ける。付けた数を返す。
    pub fn assign_ids(&mut self, base: i32) -> usize {
        let largest = self.layers.iter().map(|layer| layer.id).max().unwrap_or(-1);
        let unnumbered = self.layers.iter_mut().filter(|layer| layer.id == -1);
        unnumbered
            .zip(base.max(largest) + 1..)
            .map(|(layer, id)| layer.id = id)
            .count()
    }

    /// レイヤーの画像。大きさのないものは `None`。
    pub fn layer_image(&self, layer: &Layer, part: Part) -> io::Result<Option<Bitmap>> {
        let mask = layer.mask.as_ref();
        let area = match (part, mask) {
            (Part::Mask, Some(mask)) => mask.area,
            (Part::Mask, None) => return Ok(None),
            _ => layer.area,
        };
        if area.is_empty() {
            return Ok(None);
        }
        let read = |id: i16| self.layer_plane(layer, id);
        let pixels = if part == Part::Mask {
            let Some(mask) = read(MASK)? else { return Ok(None) };
            to_pixels(ColorMode::Grayscale, &[], &[&mask], None, mask.len())
        } else {
            let colors = (0..self.mode.colors()).map(|id| Ok(read(id as i16)?.unwrap_or_default()));
            let colors: Vec<Plane> = colors.collect::<io::Result<_>>()?;
            let mut alpha = read(ALPHA)?;
            if let (Part::Masked, Some(mask), Some(alpha)) = (part, mask, &mut alpha)
                && let Some(values) = read(MASK)?
            {
                mask.apply(&values, area, alpha);
            }
            let colors: Vec<&[u8]> = colors.iter().map(Vec::as_slice).collect();
            let count = side(area.width())? * side(area.height())?;
            to_pixels(self.mode, &self.palette, &colors, alpha.as_deref(), count)
        };
        Ok(Some(Bitmap::from_pixels(area.width(), area.height(), pixels)))
    }

    fn layer_plane(&self, layer: &Layer, id: i16) -> io::Result<Option<Plane>> {
        let Some(channel) = layer.channels.iter().find(|channel| channel.id == id) else {
            return Ok(None);
        };
        let area = match &layer.mask {
            Some(LayerMask { real: Some(real), .. }) if id == REAL_MASK => real.area,
            Some(mask) if id == MASK => mask.area,
            _ => layer.area,
        };
        if channel.content.len() < 2 || area.is_empty() {
            return Ok(None);
        }
        let mut reader = Reader::new(&channel.content);
        let shape = self.shape_of(area)?;
        Ok(shape.read(&mut reader, 1)?.pop())
    }

    fn shape_of(&self, area: Rect) -> io::Result<Shape> {
        Ok(Shape {
            width: side(area.width())?,
            height: side(area.height())?,
            depth: self.depth,
            is_large: self.is_large,
        })
    }

    /// ファイルに入っている、合成済みの画像。
    pub fn merged_image(&self) -> io::Result<Bitmap> {
        let shape = self.shape_of(self.bounds())?;
        let planes = shape.read(&mut Reader::new(&self.merged), self.channels.into())?;
        let (colors, rest) = planes.split_at(planes.len().min(self.mode.colors()));
        let alpha = rest.first().filter(|_| self.has_merged_alpha);
        let colors: Vec<&[u8]> = colors.iter().map(Vec::as_slice).collect();
        let count = shape.width * shape.height;
        let pixels = to_pixels(self.mode, &self.palette, &colors, alpha.map(Vec::as_slice), count);
        Ok(Bitmap::from_pixels(self.width, self.height, pixels))
    }
}

#[cfg(test)]
mod tests;
