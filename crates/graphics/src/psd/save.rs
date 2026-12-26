//! PSD をファイルの形に書き出す。書き換えていないところは、読んだときのまま残す。

use super::{Layer, Psd, layer::LayerMask, write_area, writer::Writer};

/// 印から色の種類までの、先頭の部分。
const SIGNATURE: &[u8] = b"8BPS";

impl Psd {
    pub fn to_bytes(&self) -> Vec<u8> {
        if !self.is_edited {
            return self.source.to_vec();
        }
        let mut out = SIGNATURE.to_vec();
        out.short(if self.is_large { 2 } else { 1 });
        out.zeros(6);
        out.short(self.channels);
        out.int(self.height);
        out.int(self.width);
        out.short(self.depth);
        out.short(self.mode as u16);
        out.sized(&self.palette);
        out.sized(&self.resource_bytes());
        let layers = self.layer_section();
        out.length(layers.len(), self.is_large);
        out.extend(layers);
        out.extend(&*self.merged);
        out
    }

    fn resource_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for resource in &self.resources {
            out.extend(resource.signature);
            out.short(resource.id);
            write_short_text(&mut out, &resource.name, 2);
            out.sized(&resource.content);
            out.zeros(resource.content.len() % 2);
        }
        out
    }

    fn layer_section(&self) -> Vec<u8> {
        let mut list = match &self.detached_layers {
            Some((_, original)) => original.to_vec(),
            None => self.layer_list(),
        };
        list.zeros(list.len() % 2);
        let mut out = Vec::new();
        out.length(list.len(), self.is_large);
        out.extend(list);
        if let Some(mask) = &self.global_mask {
            out.sized(mask);
        } else if !self.blocks.is_empty() {
            out.sized(&[]);
        }
        for block in &self.blocks {
            let detached = self.detached_layers.as_ref();
            if detached.is_some_and(|(key, _)| *key == block.key) {
                let mut block = block.clone();
                block.replace(self.layer_list(), super::DOCUMENT_UNIT);
                block.write(&mut out, self.is_large);
            } else {
                block.write(&mut out, self.is_large);
            }
        }
        out.extend(&*self.rest);
        out
    }

    fn layer_list(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let count = self.layers.len() as i16;
        out.short(if self.has_merged_alpha { -count } else { count } as u16);
        for layer in &self.layers {
            self.write_layer(layer, &mut out);
        }
        for channel in self.layers.iter().flat_map(|layer| &layer.channels) {
            out.extend(&*channel.content);
        }
        out
    }

    fn write_layer(&self, layer: &Layer, out: &mut Vec<u8>) {
        write_area(out, layer.area);
        out.short(layer.channels.len() as u16);
        for channel in &layer.channels {
            out.short(channel.id as u16);
            out.length(channel.content.len(), self.is_large);
        }
        out.extend(b"8BIM");
        out.extend(layer.recorded_blend);
        out.extend([layer.opacity, layer.is_clipped.into(), layer.flags, 0]);
        let mut extra = Vec::new();
        extra.sized(&layer.mask_bytes);
        extra.sized(&layer.range_bytes);
        write_short_text(&mut extra, &layer.raw_name, 4);
        for block in &layer.blocks {
            block.write(&mut extra, self.is_large);
        }
        extra.extend(&*layer.rest);
        out.sized(&extra);
    }
}

/// 長さに続く文字列。全体の長さを `unit` の倍数にそろえる。
fn write_short_text(out: &mut Vec<u8>, text: &[u8], unit: usize) {
    let text = &text[..text.len().min(u8::MAX.into())];
    out.push(text.len() as u8);
    out.extend(text);
    let length = text.len() + 1;
    out.zeros(length.next_multiple_of(unit) - length);
}

impl Layer {
    /// 書き換えたマスクを、書き出す形に反映する。
    pub(super) fn update_mask(&mut self) {
        self.mask_bytes = self
            .mask
            .as_ref()
            .map(LayerMask::to_bytes)
            .unwrap_or_default()
            .into();
    }
}
