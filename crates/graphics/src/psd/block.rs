//! レイヤーや文書に付く、名前の付いた付加情報。

use std::{io, sync::Arc};

use super::{chunk::Chunk, reader::Reader, writer::Writer};

/// 大きな形式で、長さを 8 バイトで表すもの。
const WIDE: [&[u8; 4]; 13] = [
    b"LMsk", b"Lr16", b"Lr32", b"Layr", b"Mt16", b"Mt32", b"Mtrn", b"Alph", b"FMsk", b"lnk2", b"FEid",
    b"FXid", b"PxSD",
];
const SIGNATURES: [&[u8]; 2] = [b"8BIM", b"8B64"];
/// 印、名前、長さ。
const HEADER: usize = 12;

#[derive(Clone, Debug)]
pub struct Block {
    signature: [u8; 4],
    pub key: [u8; 4],
    pub content: Chunk,
    padding: usize,
}

impl Block {
    pub fn new(key: &[u8; 4], content: Vec<u8>) -> Self {
        Self {
            signature: *b"8BIM",
            key: *key,
            content: content.into(),
            padding: 0,
        }
    }

    /// 続いている限り読む。後ろに残ったものは、読まずに残す。
    pub fn read_all(reader: &mut Reader, source: &Arc<Vec<u8>>, is_large: bool, unit: usize) -> Vec<Self> {
        let mut blocks = Vec::new();
        while starts_block(reader.rest()) && reader.rest().len() >= HEADER {
            let mut ahead = *reader;
            let Ok(block) = Self::read(&mut ahead, source, is_large, unit) else {
                break;
            };
            *reader = ahead;
            blocks.push(block);
        }
        blocks
    }

    fn read(reader: &mut Reader, source: &Arc<Vec<u8>>, is_large: bool, unit: usize) -> io::Result<Self> {
        let (signature, key) = (reader.array()?, reader.array()?);
        let length = reader.length(is_large && WIDE.contains(&&key))?;
        let start = reader.place();
        reader.take(length)?;
        let rest = reader.rest();
        // そろえずに続けて書かれたものもある。
        let padding = if starts_block(rest) {
            0
        } else {
            (length.next_multiple_of(unit) - length).min(rest.len())
        };
        reader.take(padding)?;
        Ok(Self {
            signature,
            key,
            content: Chunk::new(source, start..start + length),
            padding,
        })
    }

    pub fn write(&self, out: &mut Vec<u8>, is_large: bool) {
        out.extend(self.signature);
        out.extend(self.key);
        out.length(self.content.len(), is_large && WIDE.contains(&&self.key));
        out.extend(&*self.content);
        out.zeros(self.padding);
    }

    pub fn replace(&mut self, content: Vec<u8>, unit: usize) {
        self.padding = content.len().next_multiple_of(unit) - content.len();
        self.content = content.into();
    }
}

fn starts_block(bytes: &[u8]) -> bool {
    SIGNATURES.iter().any(|signature| bytes.starts_with(signature))
}
