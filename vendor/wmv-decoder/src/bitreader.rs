/// VC-1 / WMV9 Bitstream Reader

#[derive(Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    /// Bit offset of the next unread bit (MSB-first).
    position: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self::new_at(data, 0)
    }

    /// Create a reader positioned at an arbitrary bit offset (MSB-first).
    ///
    /// `bit_offset=0` is identical to `BitReader::new(data)`.
    pub fn new_at(data: &'a [u8], bit_offset: usize) -> Self {
        BitReader {
            data,
            position: bit_offset,
        }
    }

    /// The next bits, left-aligned. At least 57 of them are valid; bits past
    /// the end of the buffer are zero.
    #[inline(always)]
    fn window(&self) -> u64 {
        let byte = self.position / 8;
        let bits = match self.data.get(byte..byte + 8) {
            Some(bytes) => u64::from_be_bytes(bytes.try_into().unwrap_or([0; 8])),
            None => self.window_at_end(byte),
        };
        bits << (self.position % 8)
    }

    #[cold]
    fn window_at_end(&self, byte: usize) -> u64 {
        let mut bytes = [0; 8];
        let rest = self.data.get(byte..).unwrap_or_default();
        bytes[..rest.len()].copy_from_slice(rest);
        u64::from_be_bytes(bytes)
    }

    #[inline(always)]
    pub fn read_bits(&mut self, n: u8) -> Option<u32> {
        if n == 0 {
            return Some(0);
        }
        let end = self.position + n as usize;
        if end > self.data.len() * 8 {
            self.position = self.position.max(self.data.len() * 8);
            return None;
        }
        let result = (self.window() >> (64 - n as u32)) as u32;
        self.position = end;
        Some(result)
    }

    #[inline(always)]
    pub fn read_bit(&mut self) -> Option<bool> {
        self.read_bits(1).map(|b| b != 0)
    }

    pub fn read_bits_signed(&mut self, n: u8) -> Option<i32> {
        let v = self.read_bits(n)? as i32;
        if n == 0 {
            return Some(0);
        }
        let sign = 1i32 << (n - 1);
        Some(if v & sign != 0 { v - (sign << 1) } else { v })
    }

    /// Peek up to 32 bits without advancing.
    #[inline(always)]
    pub fn peek_bits(&self, n: u8) -> Option<u32> {
        if n == 0 {
            return Some(0);
        }
        Some((self.window() >> (64 - n as u32)) as u32)
    }

    #[inline(always)]
    pub fn skip_bits(&mut self, n: u8) {
        self.skip_bits_usize(n as usize);
    }

    /// Skip an arbitrary number of bits.
    #[inline(always)]
    pub fn skip_bits_usize(&mut self, n: usize) {
        let total = self.data.len() * 8;
        self.position = (self.position + n).min(total.max(self.position));
    }

    pub fn read_ue(&mut self) -> Option<u32> {
        let mut zeros = 0u8;
        while !self.read_bit()? {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let suffix = self.read_bits(zeros)?;
        Some((1u32 << zeros) - 1 + suffix)
    }

    pub fn read_se(&mut self) -> Option<i32> {
        let ue = self.read_ue()?;
        let v = ((ue + 1) >> 1) as i32;
        Some(if ue & 1 == 0 { -v } else { v })
    }

    pub fn byte_align(&mut self) {
        self.position = self.position.next_multiple_of(8);
    }

    pub fn remaining_bytes(&self) -> usize {
        self.data.len().saturating_sub(self.position / 8)
    }

    pub fn bits_read(&self) -> usize {
        self.position
    }

    /// Remaining bits in the underlying buffer.
    pub fn bits_left(&self) -> isize {
        (self.data.len() * 8) as isize - self.position as isize
    }

    pub fn is_empty(&self) -> bool {
        self.position / 8 >= self.data.len()
    }
}
