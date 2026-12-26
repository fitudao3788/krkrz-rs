//! 中間コードをまとめて作り、ファイルに残して次の起動で使う。

use std::{fs, path::Path};

use super::{Block, Code, Condition, End, OPERATIONS, Place, Step, UNKNOWN};

/// 中間コードの形を変えたら、ここも変える。
const SIGNATURE: &[u8; 8] = b"krkrzC02";

/// FNV-1a
fn hash(bytes: &[u8], start: u64) -> u64 {
    bytes.iter().fold(start ^ 0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

impl Code {
    /// `bytes` を直す。`starts` は、命令の始まりかもしれないアドレス。
    /// アドレスは中間コードにも入るので、同じ場所に読み込まれたときだけ、残したものを使う。
    pub fn prepare(start: u32, bytes: &[u8], starts: &[u32], cache: Option<&Path>) -> Self {
        let key = hash(bytes, start.into());
        let path = cache.map(|folder| folder.join(format!("{key:016x}.code")));
        let range = start..start + bytes.len() as u32;
        let saved = path.as_ref().and_then(|path| fs::read(path).ok());
        if let Some(code) = saved.and_then(|saved| Self::decode(range.clone(), &saved)) {
            return code;
        }
        let mut code = Self::new(range);
        code.translate_all(bytes, starts);
        if let Some(path) = path {
            // 失敗しても、次の起動でまた作る。
            let _ = path.parent().map(fs::create_dir_all);
            let temporary = path.with_extension("writing");
            let _ = fs::write(&temporary, code.encode()).and_then(|()| fs::rename(&temporary, &path));
        }
        code
    }

    /// `starts` からたどれる命令を、すべて直す。
    fn translate_all(&mut self, bytes: &[u8], starts: &[u32]) {
        let mut waiting = starts.to_vec();
        while let Some(address) = waiting.pop() {
            if !self.contains(address) || self.find(address).is_some() {
                continue;
            }
            let rest = &bytes[(address - self.base) as usize..];
            let number = self.translate(address, rest);
            let block = &self.blocks[number as usize];
            if block.target != UNKNOWN {
                waiting.push(block.target);
            }
            if matches!(block.end, End::Next | End::Branch(_) | End::Call | End::CallTo(_)) {
                waiting.push(block.next);
            }
        }
        for number in 0..self.blocks.len() {
            let Block { target, next, .. } = self.blocks[number];
            let links = [target, next].map(|address| self.find(address).unwrap_or(UNKNOWN));
            self.blocks[number].links = links;
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut writer = Vec::from(SIGNATURE);
        let long = |writer: &mut Vec<u8>, value: u32| writer.extend(value.to_le_bytes());
        long(&mut writer, self.blocks.len() as u32);
        for block in &self.blocks {
            for value in [block.address, block.steps.end, block.target, block.next] {
                long(&mut writer, value);
            }
            block.links.iter().for_each(|link| long(&mut writer, *link));
            let (kind, detail, place) = match block.end {
                End::Next => (0, 0, Place::None),
                End::Jump => (1, 0, Place::None),
                End::Branch(condition) => (2, condition as u16, Place::None),
                End::Call => (3, 0, Place::None),
                End::JumpTo(place) => (4, 0, place),
                End::CallTo(place) => (5, 0, place),
                End::Return(size) => (6, size, Place::None),
                End::Unsupported => (7, 0, Place::None),
            };
            writer.push(kind);
            writer.extend(detail.to_le_bytes());
            encode_place(&mut writer, place);
        }
        long(&mut writer, self.steps.len() as u32);
        for step in &self.steps {
            writer.extend([
                step.operation as u8,
                step.size,
                step.detail,
                step.sets_flags.into(),
            ]);
            for place in [step.to, step.from, step.third] {
                encode_place(&mut writer, place);
            }
        }
        let sum = hash(&writer, 0);
        writer.extend(sum.to_le_bytes());
        writer
    }

    /// 壊れているか、形が古ければ `None`。
    fn decode(range: std::ops::Range<u32>, file: &[u8]) -> Option<Self> {
        let (body, sum) = file.split_last_chunk::<8>()?;
        if hash(body, 0) != u64::from_le_bytes(*sum) {
            return None;
        }
        let mut reader = Reader(body.strip_prefix(SIGNATURE)?);
        let mut code = Self::new(range);
        let mut start = 0;
        for _ in 0..reader.long()? {
            let [address, end, target, next] =
                [reader.long()?, reader.long()?, reader.long()?, reader.long()?];
            let links = [reader.long()?, reader.long()?];
            let kind = reader.byte()?;
            let detail = u16::from_le_bytes([reader.byte()?, reader.byte()?]);
            let place = reader.place()?;
            let end_kind = match kind {
                0 => End::Next,
                1 => End::Jump,
                2 => End::Branch(Condition::from_number(detail as u8)?),
                3 => End::Call,
                4 => End::JumpTo(place),
                5 => End::CallTo(place),
                6 => End::Return(detail),
                _ => End::Unsupported,
            };
            code.add(Block {
                address,
                steps: start..end,
                end: end_kind,
                target,
                next,
                links,
            });
            start = end;
        }
        let count = reader.long()?;
        code.steps.reserve(count as usize);
        for _ in 0..count {
            code.steps.push(Step {
                operation: *OPERATIONS.get(usize::from(reader.byte()?))?,
                size: reader.byte()?,
                detail: reader.byte()?,
                sets_flags: reader.byte()? != 0,
                to: reader.place()?,
                from: reader.place()?,
                third: reader.place()?,
            });
        }
        (start == count).then_some(code)
    }
}

fn encode_place(writer: &mut Vec<u8>, place: Place) {
    match place {
        Place::None => writer.push(0),
        Place::Register(number) => writer.extend([1, number]),
        Place::High(number) => writer.extend([2, number]),
        Place::Vector(number) => writer.extend([3, number]),
        Place::Stack(number) => writer.extend([4, number]),
        Place::Constant(value) => {
            writer.push(5);
            writer.extend(value.to_le_bytes());
        }
        Place::Memory {
            base,
            index,
            shift,
            offset,
        } => {
            writer.extend([6, base, index, shift]);
            writer.extend(offset.to_le_bytes());
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn byte(&mut self) -> Option<u8> {
        let (byte, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*byte)
    }

    fn long(&mut self) -> Option<u32> {
        let (bytes, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(u32::from_le_bytes(*bytes))
    }

    fn place(&mut self) -> Option<Place> {
        Some(match self.byte()? {
            0 => Place::None,
            1 => Place::Register(self.byte()?),
            2 => Place::High(self.byte()?),
            3 => Place::Vector(self.byte()?),
            4 => Place::Stack(self.byte()?),
            5 => Place::Constant(self.long()?),
            6 => Place::Memory {
                base: self.byte()?,
                index: self.byte()?,
                shift: self.byte()?,
                offset: self.long()?,
            },
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_saved_code() {
        // push ebp; mov ebp, esp; mov eax, [ebp+8]; test eax, eax; je +2; inc eax; inc eax; pop ebp; ret 4
        let bytes = [
            0x55, 0x8b, 0xec, 0x8b, 0x45, 0x08, 0x85, 0xc0, 0x74, 0x02, 0x40, 0x40, 0x5d, 0xc2, 4, 0,
        ];
        let mut code = Code::new(0x2_0000..0x2_0010);
        code.translate_all(&bytes, &[0x2_0000]);
        assert_eq!(code.blocks.len(), 3);
        let mut saved = code.encode();
        let restored = Code::decode(0x2_0000..0x2_0010, &saved).unwrap();
        assert_eq!(restored.blocks, code.blocks);
        assert_eq!(restored.steps, code.steps);
        saved[20] ^= 1;
        assert!(Code::decode(0x2_0000..0x2_0010, &saved).is_none());
    }
}
