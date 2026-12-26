//! ゲームのファイルから、復号に使う値を読む。

use std::io::{self, Read};

pub const TABLE_LENGTH: usize = 0x400;
/// 埋め込まれたプラグインの展開サイズの上限。
const MAX_MODULE_SIZE: u64 = 16 << 20;

/// ゲームごとに異なる値。
pub struct Parameters {
    pub transform_order: [u8; 8],
    pub combine_order: [u8; 6],
    pub source_order: [u8; 3],
    pub split_mask: u32,
    pub split_offset: u32,
    pub table: Box<[u32; TABLE_LENGTH]>,
}

impl Parameters {
    /// 実行ファイルに zlib で埋め込まれたプラグインから探す。
    pub fn from_executable(executable: &[u8]) -> io::Result<Self> {
        for (offset, header) in executable.windows(2).enumerate() {
            let is_zlib = header[0] == 0x78 && u16::from_be_bytes([header[0], header[1]]) % 31 == 0;
            if !is_zlib {
                continue;
            }
            if let Some(module) = inflate_module(&executable[offset..])
                && let Some(parameters) = Self::from_module(&module)
            {
                return parameters;
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "復号の情報が見つかりません",
        ))
    }

    fn from_module(module: &[u8]) -> Option<io::Result<Self>> {
        const NAME: &[u8] = b"PARAMS\0";
        module
            .windows(NAME.len())
            .enumerate()
            .filter(|(_, window)| *window == NAME)
            .find_map(|(offset, _)| {
                let (parameters, rest) = named_block(&module[offset..], NAME)?;
                let (table, _) = named_block(rest, b"TABLE\0")?;
                Some(Self::parse(parameters, table))
            })
    }

    fn parse(parameters: &[u8], table: &[u8]) -> io::Result<Self> {
        let unsupported = |message| io::Error::new(io::ErrorKind::Unsupported, message);
        if parameters.len() != 22 || table.len() != TABLE_LENGTH * 4 {
            return Err(unsupported("未対応の形式の CxDec です"));
        }
        if parameters[17] != 0 {
            return Err(unsupported("未対応の乱数を使う CxDec です"));
        }
        let word = |offset| u32::from(u16::from_le_bytes([parameters[offset], parameters[offset + 1]]));
        let parsed = Self {
            transform_order: parameters[..8].try_into().unwrap(),
            combine_order: parameters[8..14].try_into().unwrap(),
            source_order: parameters[14..17].try_into().unwrap(),
            split_mask: word(18),
            split_offset: word(20),
            table: Box::new(std::array::from_fn(|index| {
                u32::from_le_bytes(table[index * 4..index * 4 + 4].try_into().unwrap())
            })),
        };
        let orders: [&[u8]; 3] = [
            &parsed.transform_order,
            &parsed.combine_order,
            &parsed.source_order,
        ];
        if !orders.into_iter().all(is_permutation) {
            return Err(unsupported("命令の並び順が不正です"));
        }
        Ok(parsed)
    }
}

fn is_permutation(order: &[u8]) -> bool {
    (0..order.len()).all(|value| order.contains(&(value as u8)))
}

fn inflate_module(stored: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = flate2::read::ZlibDecoder::new(stored);
    let mut module = vec![0; 2];
    decoder.read_exact(&mut module).ok()?;
    if module != b"MZ" {
        return None;
    }
    decoder.take(MAX_MODULE_SIZE).read_to_end(&mut module).ok()?;
    Some(module)
}

/// 「名前、16 ビットの長さ、内容」の並びから、内容と残りを取り出す。
fn named_block<'a>(data: &'a [u8], name: &[u8]) -> Option<(&'a [u8], &'a [u8])> {
    let (length, rest) = data.strip_prefix(name)?.split_first_chunk::<2>()?;
    rest.split_at_checked(usize::from(u16::from_le_bytes(*length)))
}
