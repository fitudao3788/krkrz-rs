//! レイヤーの並びと、その画素や性質の書き換え。

use std::ops::Range;

use super::{
    ALPHA, Channel, ColorMode, Descriptor, Layer, LayerKind, LayerMask, MASK, Psd, layer::REAL_MASK,
    reader::Reader, writer::Writer,
};
use crate::{Bitmap, Rect};

/// 縮めない画素と、PackBits で縮めた画素の印。
const RAW: u16 = 0;
const PACKED: u16 = 1;
/// PackBits の 1 つのまとまりの上限。
const LONGEST_RUN: usize = 128;

fn pack(line: &[u8], out: &mut Vec<u8>) {
    let mut rest = line;
    while let [first, ..] = rest {
        let same = rest
            .iter()
            .take(LONGEST_RUN)
            .take_while(|value| *value == first)
            .count();
        let length = if same > 1 {
            out.extend([(257 - same) as u8, *first]);
            same
        } else {
            let next_run = rest.windows(2).position(|pair| pair[0] == pair[1]);
            let length = next_run.unwrap_or(rest.len()).min(LONGEST_RUN);
            out.push(length as u8 - 1);
            out.extend(&rest[..length]);
            length
        };
        rest = &rest[length..];
    }
}

/// `0xAARRGGBB` の画素から、`shift` ビット目から始まる成分を取り出す。
fn component(image: &Bitmap, shift: u32) -> Vec<u8> {
    image
        .pixels()
        .iter()
        .map(|pixel| (pixel >> shift) as u8)
        .collect()
}

fn area_of(image: &Bitmap, left: i32, top: i32) -> Rect {
    Rect {
        left,
        top,
        right: left + image.width(),
        bottom: top + image.height(),
    }
}

impl Psd {
    /// 白い画像だけがある、新しい文書。
    pub fn blank(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 || super::side(width).is_err() || super::side(height).is_err() {
            return None;
        }
        let mut merged = Vec::new();
        merged.short(RAW);
        merged.resize(merged.len() + width as usize * height as usize * 3, 255);
        let mut psd = Self::empty(width, height);
        psd.merged = merged.into();
        psd.is_edited = true;
        Some(psd)
    }

    fn accepts_pixels(&self) -> bool {
        self.depth == 8 && self.mode == ColorMode::Rgb
    }

    fn channel(&self, id: i16, plane: &[u8], width: i32) -> Channel {
        let (mut lengths, mut packed) = (Vec::new(), Vec::new());
        lengths.short(PACKED);
        for line in plane.chunks_exact(width.max(1) as usize) {
            let start = packed.len();
            pack(line, &mut packed);
            let length = packed.len() - start;
            if self.is_large {
                lengths.length(length, false);
            } else {
                lengths.short(length as u16);
            }
        }
        lengths.extend(packed);
        Channel {
            id,
            content: lengths.into(),
        }
    }

    fn color_channels(&self, image: &Bitmap) -> Vec<Channel> {
        [(ALPHA, 24), (0, 16), (1, 8), (2, 0)]
            .map(|(id, shift)| self.channel(id, &component(image, shift), image.width()))
            .into()
    }

    fn unused_id(&self) -> i32 {
        self.layers.iter().map(|layer| layer.id).fold(0, i32::max) + 1
    }

    /// 並びを書き換えて、フォルダーとの関係を付け直す。
    fn rearrange<T>(&mut self, change: impl FnOnce(&mut Vec<Layer>) -> T) -> T {
        let result = change(&mut self.layers);
        self.is_edited = true;
        self.link_folders();
        result
    }

    /// 書き換えるレイヤー。
    pub fn edit(&mut self, index: usize) -> Option<&mut Layer> {
        let layer = self.layers.get_mut(index)?;
        self.is_edited = true;
        Some(layer)
    }

    pub fn delete(&mut self, index: usize) -> bool {
        if index >= self.layers.len() {
            return false;
        }
        self.rearrange(|layers| layers.remove(index));
        true
    }

    /// 1 枚だけを動かす。`to` は、取り除いた後の並びでの番号。
    pub fn move_layer(&mut self, from: usize, to: usize) -> bool {
        let count = self.layers.len();
        if from >= count || to >= count {
            return false;
        }
        if from != to {
            self.rearrange(|layers| {
                let layer = layers.remove(from);
                layers.insert(to, layer);
            });
        }
        true
    }

    /// フォルダーなら、その区切りと中身を含めた範囲。
    pub fn group(&self, index: usize) -> Option<Range<usize>> {
        let layer = self.layers.get(index)?;
        if layer.kind != LayerKind::Folder {
            return Some(index..index + 1);
        }
        let mut depth = 0;
        for start in (0..index).rev() {
            match self.layers[start].kind {
                LayerKind::Folder => depth += 1,
                LayerKind::Hidden if depth == 0 => return Some(start..index + 1),
                LayerKind::Hidden => depth -= 1,
                _ => {}
            }
        }
        Some(index..index + 1)
    }

    /// `to` は、取り除く前の並びでの番号。
    pub fn move_range(&mut self, range: Range<usize>, to: usize) -> bool {
        let count = self.layers.len();
        if range.is_empty() || range.end > count || to > count {
            return false;
        }
        if to < range.start {
            self.rearrange(|layers| layers[to..range.end].rotate_right(range.len()));
        } else if to > range.end {
            self.rearrange(|layers| layers[range.start..to].rotate_left(range.len()));
        }
        true
    }

    /// 同じフォルダーの中の、隣のものと入れ替える。動いた後の番号を返す。
    pub fn move_beside(&mut self, index: usize, is_up: bool) -> Option<usize> {
        let group = self.group(index)?;
        let parent = self.layers[index].parent;
        if is_up {
            let next = group.end;
            let top = match self.layers.get(next)?.kind {
                LayerKind::Folder if parent == Some(next) => return None,
                // 上のフォルダーは、その区切りから始まる。
                LayerKind::Hidden => (next + 1..self.layers.len())
                    .find(|&top| self.group(top).is_some_and(|found| found.start == next))?,
                _ => next,
            };
            self.move_range(group.clone(), top + 1);
            Some(index + top + 1 - next)
        } else {
            let previous = group.start.checked_sub(1)?;
            if self.layers[previous].kind == LayerKind::Hidden {
                return None;
            }
            let start = self.group(previous)?.start;
            self.move_range(group.clone(), start);
            Some(index - (group.start - start))
        }
    }

    fn insert(&mut self, mut layer: Layer, place: Option<usize>) -> usize {
        layer.set_id(self.unused_id());
        let count = self.layers.len();
        let place = place.filter(|place| *place <= count).unwrap_or(count);
        self.rearrange(|layers| layers.insert(place, layer));
        place
    }

    pub fn duplicate(&mut self, index: usize) -> Option<usize> {
        let layer = self.layers.get(index)?.clone();
        Some(self.insert(layer, Some(index + 1)))
    }

    /// 別の文書のレイヤーを写す。`place` がなければ、いちばん上に加える。
    pub fn copy_layer(&mut self, from: &Self, index: usize, place: Option<usize>) -> Option<usize> {
        let is_same = (from.is_large, from.depth, from.mode) == (self.is_large, self.depth, self.mode);
        let layer = from.layers.get(index).filter(|_| is_same)?.clone();
        Some(self.insert(layer, place))
    }

    pub fn add_layer(
        &mut self,
        name: &str,
        (left, top): (i32, i32),
        image: &Bitmap,
        blend: [u8; 4],
        opacity: u8,
        place: Option<usize>,
    ) -> Option<usize> {
        if !self.accepts_pixels() {
            return None;
        }
        let mut layer = Layer {
            area: area_of(image, left, top),
            channels: self.color_channels(image),
            blend,
            recorded_blend: blend,
            opacity,
            fill_opacity: 255,
            ..Layer::default()
        };
        layer.rename(name);
        Some(self.insert(layer, place))
    }

    /// 左上の場所とマスクを残して、画素を差し替える。
    pub fn set_pixels(&mut self, index: usize, image: &Bitmap) -> bool {
        if !self.accepts_pixels() || index >= self.layers.len() {
            return false;
        }
        let mut channels = self.color_channels(image);
        let layer = &mut self.layers[index];
        channels.extend(layer.channels.drain(..).filter(|channel| is_mask(channel.id)));
        layer.channels = channels;
        layer.area = area_of(image, layer.area.left, layer.area.top);
        self.is_edited = true;
        true
    }

    /// 青の成分を、マスクの値にする。
    pub fn set_mask_pixels(&mut self, index: usize, image: &Bitmap, (left, top): (i32, i32)) -> bool {
        if self.depth != 8 || index >= self.layers.len() {
            return false;
        }
        let channel = self.channel(MASK, &component(image, 0), image.width());
        let layer = &mut self.layers[index];
        layer.channels.retain(|channel| !is_mask(channel.id));
        layer.channels.push(channel);
        layer.edit_mask(|mask| {
            mask.real = None;
            mask.area = area_of(image, left, top);
        });
        self.is_edited = true;
        true
    }

    pub fn set_merged_image(&mut self, image: &Bitmap) -> bool {
        if !self.accepts_pixels() || (image.width(), image.height()) != (self.width, self.height) {
            return false;
        }
        let mut merged = Vec::new();
        merged.short(RAW);
        self.channels = self.channels.clamp(3, 4);
        for shift in [16, 8, 0, 24].into_iter().take(self.channels.into()) {
            merged.extend(component(image, shift));
        }
        self.merged = merged.into();
        self.is_edited = true;
        true
    }

    /// 文書に付く付加情報を書き換える。`None` なら取り除く。
    pub(super) fn set_document_block(&mut self, key: &[u8; 4], content: Option<Vec<u8>>) {
        let Some(place) = self.blocks.iter().position(|block| block.key == *key) else {
            return;
        };
        match content {
            Some(content) => self.blocks[place].replace(content, super::DOCUMENT_UNIT),
            None => {
                self.blocks.remove(place);
            }
        }
        self.is_edited = true;
    }

    pub(super) fn document_block(&self, key: &[u8; 4]) -> Option<&[u8]> {
        let block = self.blocks.iter().find(|block| block.key == *key)?;
        Some(&block.content)
    }
}

fn is_mask(id: i16) -> bool {
    matches!(id, MASK | REAL_MASK)
}

impl Layer {
    pub fn rename(&mut self, name: &str) {
        self.raw_name = name.as_bytes()[..name.len().min(u8::MAX.into())].into();
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut content = Vec::new();
        content.text(&units);
        self.set_block(b"luni", content);
        self.name = Some(name.into());
    }

    fn set_id(&mut self, id: i32) {
        self.id = id;
        self.set_block(b"lyid", id.to_be_bytes().into());
    }

    pub fn set_fill_opacity(&mut self, opacity: u8) {
        self.fill_opacity = opacity;
        self.set_block(b"iOpa", vec![opacity, 0, 0, 0]);
    }

    pub fn set_visible(&mut self, is_visible: bool) {
        self.flags = self.flags & !2 | u8::from(!is_visible) << 1;
    }

    pub fn set_blend(&mut self, blend: [u8; 4]) {
        (self.blend, self.recorded_blend) = (blend, blend);
        // フォルダーでは、付加情報に書いてあるほうが使われる。
        if let Some(block) = self.block(b"lsct")
            && block.content.len() >= 12
        {
            let mut content = block.content.to_vec();
            content[8..12].copy_from_slice(&blend);
            self.set_block(b"lsct", content);
        }
    }

    /// マスクがなければ、外を隠すものを作る。
    pub fn edit_mask(&mut self, change: impl FnOnce(&mut LayerMask)) {
        change(self.mask.get_or_insert_default());
        self.update_mask();
    }

    /// 付加情報のうち、先頭の `skip` バイトの後にある、名前の付いた値。
    pub fn descriptor(&self, key: &[u8; 4], skip: usize) -> Option<Descriptor> {
        let content = self.block(key)?.content.get(skip..)?;
        Descriptor::read(&mut Reader::new(content)).ok()
    }

    pub fn set_descriptor(&mut self, key: &[u8; 4], skip: usize, descriptor: &Descriptor) {
        let head = self.block(key).and_then(|block| block.content.get(..skip));
        let mut content = head.unwrap_or_default().to_vec();
        descriptor.write(&mut content);
        content.zeros(content.len().next_multiple_of(4) - content.len());
        self.set_block(key, content);
    }
}
