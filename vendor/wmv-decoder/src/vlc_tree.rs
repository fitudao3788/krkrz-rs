//! Bit-by-bit Huffman/VLC decoder (upstream get_vlc2 equivalent strategy).
//!
//! MSMPEG4/WMV2 DC tables contain code lengths up to 24 bits, so a flat table
//! covers only the first bits and longer codes continue in a tree.

use crate::bitreader::BitReader;

#[derive(Clone, Copy, Default)]
struct Node {
    left: Option<usize>,
    right: Option<usize>,
    sym: Option<i32>,
}

/// Number of bits resolved by one table lookup.
const TABLE_BITS: u8 = 10;

#[derive(Clone, Copy)]
enum Shortcut {
    /// No code starts with these bits.
    Invalid,
    Symbol { sym: i32, len: u8 },
    /// The code is longer than the table; continue from this node.
    Continue(u32),
}

/// MSB-first VLC tree.
#[derive(Clone)]
pub struct VlcTree {
    nodes: Vec<Node>,
    table: Vec<Shortcut>,
}

impl Default for VlcTree {
    fn default() -> Self {
        Self::new()
    }
}

impl VlcTree {
    pub fn new() -> Self {
        VlcTree {
            nodes: vec![Node::default()],
            table: vec![Shortcut::Invalid; 1 << TABLE_BITS],
        }
    }

    pub fn insert(&mut self, code: u32, len: u8, sym: i32) {
        let mut cur = 0usize;
        for bitpos in (0..len).rev() {
            let bit_is_one = ((code >> bitpos) & 1) != 0;

            // Avoid holding a mutable reference into `self.nodes` across a `push()`.
            // (A push may reallocate and would invalidate such a reference.)
            let next = if !bit_is_one {
                self.nodes[cur].left
            } else {
                self.nodes[cur].right
            };
            cur = match next {
                Some(i) => i,
                None => {
                    let i = self.nodes.len();
                    self.nodes.push(Node::default());
                    if !bit_is_one {
                        self.nodes[cur].left = Some(i);
                    } else {
                        self.nodes[cur].right = Some(i);
                    }
                    i
                }
            };
            if len - bitpos == TABLE_BITS && len > TABLE_BITS {
                self.table[(code >> bitpos) as usize & ((1 << TABLE_BITS) - 1)] =
                    Shortcut::Continue(cur as u32);
            }
        }
        self.nodes[cur].sym = Some(sym);
        if len <= TABLE_BITS {
            let spare = TABLE_BITS - len;
            let start = ((code as usize) << spare) & ((1 << TABLE_BITS) - 1);
            self.table[start..start + (1 << spare)].fill(Shortcut::Symbol { sym, len });
        }
    }

    /// Decode a symbol. Returns None on EOF or invalid code path.
    #[inline(always)]
    pub fn decode(&self, br: &mut BitReader<'_>) -> Option<i32> {
        match self.table[br.peek_bits(TABLE_BITS)? as usize] {
            Shortcut::Symbol { sym, len } => {
                br.read_bits(len)?;
                Some(sym)
            }
            Shortcut::Continue(node) => {
                br.read_bits(TABLE_BITS)?;
                self.decode_from(node as usize, br)
            }
            Shortcut::Invalid => None,
        }
    }

    fn decode_from(&self, mut cur: usize, br: &mut BitReader<'_>) -> Option<i32> {
        loop {
            if let Some(sym) = self.nodes[cur].sym {
                return Some(sym);
            }
            let bit = br.read_bit()?;
            cur = if !bit {
                self.nodes[cur].left?
            } else {
                self.nodes[cur].right?
            };
        }
    }
}
