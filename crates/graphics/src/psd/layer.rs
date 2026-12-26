//! レイヤーと、そのマスク。

use std::io;

use super::{
    area,
    block::Block,
    chunk::Chunk,
    descriptor::{Descriptor, Item},
    reader::Reader,
    text::TextInfo,
    write_area,
};
use crate::Rect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LayerKind {
    #[default]
    Normal = 0,
    /// フォルダーの終わりを表す、見えないレイヤー。
    Hidden = 1,
    Folder = 2,
    Adjust = 3,
    Fill = 4,
    Text = 5,
}

#[derive(Clone, Debug, Default)]
pub struct LayerMask {
    pub area: Rect,
    /// 範囲の外の値。
    pub outside: u8,
    pub flags: u8,
    /// 利用者が描いたマスク。もとの値が、パスと合わせた結果のときにある。
    pub real: Option<RealMask>,
    pub user: MaskStrength,
    pub vector: MaskStrength,
}

#[derive(Clone, Copy, Debug)]
pub struct RealMask {
    pub flags: u8,
    pub outside: u8,
    pub area: Rect,
}

/// マスクの効き方。
#[derive(Clone, Copy, Debug, Default)]
pub struct MaskStrength {
    pub density: Option<u8>,
    /// ぼかす幅。
    pub feather: Option<f64>,
}

/// 表示の状態をまとめて切り替える、レイヤーカンプでの状態。
#[derive(Clone, Copy, Debug)]
pub struct LayerState {
    pub comp: i64,
    pub offset: (i64, i64),
    pub is_visible: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Layer {
    pub area: Rect,
    pub kind: LayerKind,
    /// 文字コードの分からない名前。
    pub raw_name: Vec<u8>,
    pub name: Option<String>,
    /// 付いていなければ -1。
    pub id: i32,
    /// 入っているフォルダーの番号。
    pub parent: Option<usize>,
    pub blend: [u8; 4],
    pub opacity: u8,
    pub fill_opacity: u8,
    pub is_clipped: bool,
    pub flags: u8,
    pub mask: Option<LayerMask>,
    pub states: Vec<LayerState>,
    pub text: Option<TextInfo>,
    pub(super) channels: Vec<Channel>,
    /// レイヤーの一覧に書いてある合成方法。フォルダーでは `blend` と違うことがある。
    pub(super) recorded_blend: [u8; 4],
    pub(super) mask_bytes: Chunk,
    pub(super) range_bytes: Chunk,
    pub blocks: Vec<Block>,
    /// 付加情報の後ろに残ったもの。
    pub(super) rest: Chunk,
}

#[derive(Clone, Debug)]
pub(super) struct Channel {
    pub id: i16,
    pub content: Chunk,
}

pub(super) const ALPHA: i16 = -1;
pub(super) const MASK: i16 = -2;
pub(super) const REAL_MASK: i16 = -3;

impl LayerMask {
    pub const DISABLED: u8 = 2;
    const HAS_STRENGTH: u8 = 16;

    pub(super) fn read(bytes: &[u8]) -> io::Result<Option<Self>> {
        if bytes.is_empty() {
            return Ok(None);
        }
        let reader = &mut Reader::new(bytes);
        let mut mask = Self {
            area: area(reader)?,
            outside: reader.byte()?,
            flags: reader.byte().unwrap_or(0),
            ..Self::default()
        };
        if bytes.len() >= 36 {
            mask.real = Some(RealMask {
                flags: reader.byte()?,
                outside: reader.byte()?,
                area: area(reader)?,
            });
        }
        if mask.flags & Self::HAS_STRENGTH != 0 {
            let present = reader.byte().unwrap_or(0);
            for (strength, shift) in [(&mut mask.user, 0), (&mut mask.vector, 2)] {
                if present >> shift & 1 != 0 {
                    strength.density = reader.byte().ok();
                }
                if present >> shift & 2 != 0 {
                    strength.feather = reader.double().ok();
                }
            }
        }
        Ok(Some(mask))
    }

    pub(super) fn to_bytes(&self) -> Vec<u8> {
        let strengths = [self.user, self.vector];
        let has_strength = strengths
            .iter()
            .any(|strength| strength.density.is_some() || strength.feather.is_some());
        let mut out = Vec::new();
        write_area(&mut out, self.area);
        out.push(self.outside);
        out.push(self.flags & !Self::HAS_STRENGTH | (u8::from(has_strength) * Self::HAS_STRENGTH));
        if let Some(real) = &self.real {
            out.extend([real.flags, real.outside]);
            write_area(&mut out, real.area);
        }
        if has_strength {
            let bits = |strength: MaskStrength| {
                u8::from(strength.density.is_some()) | u8::from(strength.feather.is_some()) << 1
            };
            out.push(bits(self.user) | bits(self.vector) << 2);
            for strength in strengths {
                out.extend(strength.density);
                out.extend(strength.feather.iter().flat_map(|feather| feather.to_be_bytes()));
            }
        }
        // 短いものは、決まった長さにそろえる。
        out.resize(out.len().max(20).next_multiple_of(2), 0);
        out
    }

    /// `area` にある画像の不透明度に、マスクを掛ける。
    pub(super) fn apply(&self, values: &[u8], area: Rect, alpha: &mut [u8]) {
        let width = area.width() as usize;
        for (y, line) in (area.top..).zip(alpha.chunks_exact_mut(width)) {
            for (x, alpha) in (area.left..).zip(line) {
                let value = if self.area.contains(x, y) {
                    let line = (y - self.area.top) as usize * self.area.width() as usize;
                    values.get(line + (x - self.area.left) as usize).copied()
                } else {
                    None
                };
                let value = u32::from(value.unwrap_or(self.outside));
                *alpha = ((u32::from(*alpha) * value + 127) / 255) as u8;
            }
        }
    }
}

impl Layer {
    pub fn is_visible(&self) -> bool {
        self.flags & 2 == 0
    }

    pub fn block(&self, key: &[u8; 4]) -> Option<&Block> {
        self.blocks.iter().find(|block| block.key == *key)
    }

    pub(super) fn set_block(&mut self, key: &[u8; 4], content: Vec<u8>) {
        match self.blocks.iter_mut().find(|block| block.key == *key) {
            Some(block) => block.replace(content, 1),
            None => self.blocks.push(Block::new(key, content)),
        }
    }

    /// ブレンドする範囲。黒い側と白い側の値を、元と下の色について並べたもの。
    pub fn blending_ranges(&self) -> Vec<(i32, i32)> {
        let (pairs, _) = self.range_bytes.as_chunks::<8>();
        pairs
            .iter()
            .filter_map(|pair| {
                let mut reader = Reader::new(pair);
                Some((reader.int().ok()?, reader.int().ok()?))
            })
            .collect()
    }

    /// 付加情報から、レイヤーの性質を読み取る。`dpi` は文書の解像度。
    pub(super) fn interpret(&mut self, dpi: f64) {
        for block in self.blocks.clone() {
            // 画像を読むのには要らないので、壊れていても続ける。
            let _ = self.read_block(&block.key, &block.content, dpi);
        }
    }

    fn read_block(&mut self, key: &[u8; 4], content: &[u8], dpi: f64) -> io::Result<()> {
        let mut reader = Reader::new(content);
        match key {
            b"luni" => self.name = Some(reader.text()?),
            b"lyid" => self.id = reader.int()?,
            b"iOpa" => self.fill_opacity = reader.byte()?,
            b"lsct" => {
                self.kind = match reader.long()? {
                    1 | 2 => LayerKind::Folder,
                    3 => LayerKind::Hidden,
                    _ => self.kind,
                };
                if reader.rest().len() >= 8 {
                    reader.take(4)?;
                    // フォルダーの本当の合成方法は、こちらに書かれている。
                    self.blend = reader.array()?;
                }
            }
            b"SoCo" | b"GdFl" | b"PtFl" => self.kind = LayerKind::Fill,
            b"levl" | b"curv" | b"brit" | b"blnc" | b"hue " | b"hue2" | b"selc" | b"thrs" | b"nvrt"
            | b"post" | b"grdm" | b"mixr" | b"expA" | b"phfl" | b"vibA" | b"blwh" | b"clrL" => {
                self.kind = LayerKind::Adjust
            }
            b"TySh" => {
                self.kind = LayerKind::Text;
                self.text = Some(TextInfo::read(content, dpi)?);
            }
            b"shmd" => self.read_metadata(reader)?,
            _ => {}
        }
        Ok(())
    }

    /// レイヤーカンプごとの状態。
    fn read_metadata(&mut self, mut reader: Reader) -> io::Result<()> {
        for _ in 0..reader.long()? {
            reader.take(4)?;
            let key: [u8; 4] = reader.array()?;
            reader.take(4)?;
            let length = reader.length(false)?;
            let mut content = reader.section(length)?;
            if &key != b"cmls" || content.long()? != 16 {
                continue;
            }
            let info = Descriptor::read(&mut content)?;
            for state in info.list("layerSettings").iter().filter_map(Item::descriptor) {
                let Some(comp) = state.list("compList").first().and_then(Item::number) else {
                    continue;
                };
                let offset = state.child("Ofst");
                let along = |name| offset.and_then(|offset| offset.integer(name)).unwrap_or(0);
                self.states.push(LayerState {
                    comp: comp as i64,
                    offset: (along("Hrzn"), along("Vrtc")),
                    is_visible: state.flag("enab").unwrap_or_else(|| self.is_visible()),
                });
            }
        }
        Ok(())
    }
}
