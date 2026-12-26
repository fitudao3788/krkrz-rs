//! `PackinOne.dll` のうち、値をバイナリーで保存する機能（データパック）。
//!
//! 先頭 16 バイト（`TJS/`、圧縮方法、`s0`、検査の種、暗号方法、鍵の素の長さ）と鍵の素に続けて、値を種類・検査値・中身の順に並べる。

mod cipher;
mod picture;

use std::{borrow::Cow, rc::Rc};

use blake2::{
    Blake2sMac,
    digest::{Mac, consts::U8},
};
use krkrz_graphics::{
    Bitmap,
    load::{JpegOptions, encode_jpeg, encode_png},
};
use krkrz_tjs2::{Call, ClassBuilder, Error, Object, Result, Str, Value, flag};
use lz4_flex::block::{compress_into, decompress_into_with_dict, get_maximum_output_size};
use twox_hash::XxHash32;

use crate::{engine::engine, native::layer::Layer};

const MAGIC: &[u8; 4] = b"TJS/";
const HEADER_SIZE: usize = 16;
const PLAIN: u8 = b'n';
const LZ4: u8 = b'4';
/// 圧縮するときの区切り。
const BLOCK_SIZE: usize = 0x1000;
/// 前の区切りを参照できる距離。
const WINDOW_SIZE: usize = 0x1_0000;
const DEFAULT_QUALITY: u8 = 90;

const VOID: u8 = 0;
const NULL: u8 = 1;
const STRING: u8 = 2;
const OCTET: u8 = 3;
const INTEGER: u8 = 4;
const REAL: u8 = 5;
const ARRAY: u8 = 0x81;
const DICTIONARY: u8 = 0xc1;

fn broken() -> Error {
    Error::message("データパックが壊れています")
}

/// 値の並びが壊れていないことを確かめるための数列。
struct Checker([u8; 3]);

impl Checker {
    fn new(seed: u32) -> Self {
        let [first, second, third, fourth] = seed.to_le_bytes();
        Self([first ^ fourth, second, third])
    }

    fn advance(&mut self) {
        let [oldest, middle, newest] = self.0;
        let mixed = oldest ^ oldest << 1;
        self.0 = [middle, newest, (mixed >> 2 ^ newest) >> 3 ^ newest ^ mixed];
    }

    fn check(&mut self, kind: u8) -> u8 {
        if kind != VOID {
            self.advance();
        }
        self.0[2]
    }

    fn finish(mut self) -> u32 {
        (0..3).for_each(|_| self.advance());
        let [oldest, middle, newest] = self.0;
        u32::from_be_bytes([0, oldest, middle, newest])
    }
}

struct Writer {
    bytes: Vec<u8>,
    /// ないときは、検査値を 0 とする。
    checker: Option<Checker>,
}

impl Writer {
    fn count(&mut self, count: usize) {
        self.bytes.extend((count as u32).to_le_bytes());
    }

    fn text(&mut self, text: &Str) {
        self.count(text.len());
        self.bytes
            .extend(text.units().iter().flat_map(|unit| unit.to_le_bytes()));
    }

    fn kind(&mut self, kind: u8) {
        let check = self.checker.as_mut().map_or(0, |checker| checker.check(kind));
        self.bytes.extend([kind, check]);
    }

    fn value(&mut self, value: &Value) -> Result<()> {
        match value {
            Value::Void => self.kind(VOID),
            Value::Object(None, _) => self.kind(NULL),
            Value::String(text) => {
                self.kind(STRING);
                self.text(text);
            }
            Value::Octet(octet) => {
                self.kind(OCTET);
                self.count(octet.len());
                self.bytes.extend(&octet[..]);
            }
            Value::Integer(number) => {
                self.kind(INTEGER);
                self.bytes.extend(number.to_le_bytes());
            }
            Value::Real(number) => {
                self.kind(REAL);
                self.bytes.extend(number.to_le_bytes());
            }
            Value::Object(Some(object), _) => self.object(object)?,
        }
        Ok(())
    }

    fn object(&mut self, object: &Object) -> Result<()> {
        if let Some(items) = object.items() {
            let items = items.borrow().clone();
            self.kind(ARRAY);
            self.count(items.len());
            return items.iter().try_for_each(|item| self.value(item));
        }
        if !object.is_dictionary() {
            return Err(Error::message(
                "配列と辞書のほかのオブジェクトは、データパックに保存できません",
            ));
        }
        let mut members = object.members();
        members.sort_by(|(left, _), (right, _)| left.units().cmp(right.units()));
        self.kind(DICTIONARY);
        self.count(members.len());
        members.iter().try_for_each(|(name, value)| {
            self.text(name);
            self.value(value)
        })
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    checker: Checker,
}

impl Reader<'_> {
    fn take(&mut self, size: usize) -> Result<&[u8]> {
        let (taken, rest) = self.bytes.split_at_checked(size).ok_or_else(broken)?;
        self.bytes = rest;
        Ok(taken)
    }

    fn array<const SIZE: usize>(&mut self) -> Result<[u8; SIZE]> {
        self.take(SIZE)?.try_into().map_err(|_| broken())
    }

    fn count(&mut self) -> Result<usize> {
        Ok(u32::from_le_bytes(self.array()?) as usize)
    }

    fn text(&mut self) -> Result<Str> {
        let size = self.count()?.checked_mul(2).ok_or_else(broken)?;
        let units: Vec<u16> = self
            .take(size)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect();
        Ok(Str::from_units(units))
    }

    fn value(&mut self) -> Result<Value> {
        let [kind, check] = self.array()?;
        if self.checker.check(kind) != check {
            return Err(broken());
        }
        Ok(match kind {
            VOID => Value::Void,
            NULL => Value::NULL,
            STRING => self.text()?.into(),
            OCTET => {
                let size = self.count()?;
                Value::Octet(Rc::from(self.take(size)?))
            }
            INTEGER => Value::Integer(i64::from_le_bytes(self.array()?)),
            REAL => Value::Real(f64::from_le_bytes(self.array()?)),
            ARRAY => {
                let count = self.count()?;
                Object::array((0..count).map(|_| self.value()).collect::<Result<_>>()?).into()
            }
            DICTIONARY => {
                let dictionary = Object::dictionary();
                for _ in 0..self.count()? {
                    let name = self.text()?;
                    dictionary.put(name, self.value()?, flag::IGNORE_PROPERTY);
                }
                dictionary.into()
            }
            _ => return Err(broken()),
        })
    }
}

fn compress(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = vec![0; get_maximum_output_size(BLOCK_SIZE)];
    for block in bytes.chunks(BLOCK_SIZE) {
        let size = compress_into(block, &mut buffer).map_err(|_| broken())?;
        output.extend((size as u16).to_le_bytes());
        output.extend(&buffer[..size]);
    }
    Ok(output)
}

fn decompress(mut bytes: &[u8]) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    // 原作は、区切りを 4 バイト大きく作ることがある。
    let mut buffer = vec![0; BLOCK_SIZE * 2];
    while let Some((size, rest)) = bytes.split_first_chunk() {
        let (block, rest) = rest
            .split_at_checked(u16::from_le_bytes(*size).into())
            .ok_or_else(broken)?;
        let window = &output[output.len().saturating_sub(WINDOW_SIZE)..];
        let size = decompress_into_with_dict(block, &mut buffer, window).map_err(|_| broken())?;
        output.extend(&buffer[..size]);
        bytes = rest;
    }
    Ok(output)
}

/// 保存の仕方。
#[derive(Default)]
struct Options {
    seed: u32,
    is_compressed: bool,
    /// 0 なら暗号を掛けない。
    cipher: u16,
    /// 鍵の素。ファイルにも書く。
    vector: Vec<u8>,
    /// ファイルに書かない鍵の素。あれば、こちらを使う。
    outer_vector: Vec<u8>,
}

/// 鍵の素の値。文字列は、終わりの 0 も含める。
fn key_material(value: Option<Value>) -> Vec<u8> {
    match value {
        Some(Value::Octet(bytes)) => bytes.to_vec(),
        Some(Value::String(text)) => {
            let units = text.units().iter().chain([&0]);
            units.flat_map(|unit| unit.to_le_bytes()).collect()
        }
        _ => Vec::new(),
    }
}

fn option(call: &Call, index: usize, name: &str) -> Option<Value> {
    call.given(index)
        .and_then(Value::as_object)
        .and_then(|options| options.slot(&name.into()))
}

fn encode(value: &Value, options: &Options) -> Result<Vec<u8>> {
    let seed = if options.seed == 0 {
        u32::from_le_bytes([MAGIC[0], MAGIC[1], MAGIC[2], 0])
    } else {
        options.seed
    };
    let mut writer = Writer {
        bytes: Vec::new(),
        checker: Some(Checker::new(seed)),
    };
    writer.value(value)?;
    let Writer { mut bytes, checker } = writer;
    bytes.extend(checker.map_or(0, Checker::finish).to_le_bytes());

    if options.is_compressed {
        bytes = compress(&bytes)?;
    }
    let vector_size = u16::try_from(options.vector.len()).map_err(|_| Error::message("iv が長すぎます"))?;
    if options.cipher != 0 {
        let vector = [&options.outer_vector, &options.vector][usize::from(options.outer_vector.is_empty())];
        cipher::apply(&mut bytes, options.cipher.into(), seed, vector)?;
    }
    let mut output = MAGIC.to_vec();
    output.extend([if options.is_compressed { LZ4 } else { PLAIN }, b's', b'0', 0]);
    output.extend(seed.to_le_bytes());
    output.extend(options.cipher.to_le_bytes());
    output.extend(vector_size.to_le_bytes());
    output.extend(&options.vector);
    output.extend(bytes);
    Ok(output)
}

fn decode(bytes: &[u8], outer_vector: &[u8]) -> Result<Value> {
    let (header, body) = bytes.split_at_checked(HEADER_SIZE).ok_or_else(broken)?;
    if &header[..4] != MAGIC || &header[5..8] != b"s0\0" {
        return Err(Error::message("対応していない形式のデータパックです"));
    }
    let half = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
    let seed = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let (vector, body) = body.split_at_checked(half(14).into()).ok_or_else(broken)?;
    let mut body = Cow::Borrowed(body);
    if half(12) != 0 {
        let vector = if outer_vector.is_empty() {
            vector
        } else {
            outer_vector
        };
        cipher::apply(body.to_mut(), half(12).into(), seed, vector)?;
    }
    let body = match header[4] {
        LZ4 => Cow::Owned(decompress(&body)?),
        PLAIN => body,
        _ => return Err(broken()),
    };
    let mut reader = Reader {
        bytes: &body,
        checker: Checker::new(seed),
    };
    let value = reader.value()?;
    let check = u32::from_le_bytes(reader.array()?);
    if reader.checker.finish() != check {
        return Err(broken());
    }
    Ok(value)
}

/// オクテット列か、ファイル名の指すファイルの中身。
fn read(source: &Value) -> Result<Cow<'_, [u8]>> {
    Ok(match source {
        Value::Octet(bytes) => Cow::Borrowed(&bytes[..]),
        name => engine()
            .storage
            .borrow_mut()
            .read(&name.string()?.to_string())?
            .into(),
    })
}

fn load(call: &Call) -> Result<Value> {
    call.require(1)?;
    let bytes = read(call.arg(0))?;
    let outer_vector = key_material(option(call, 1, "outeriv"));
    if bytes.starts_with(MAGIC) {
        return decode(&bytes, &outer_vector);
    }
    let pack = picture::extract(&bytes).ok_or_else(|| Error::message("データパックが見つかりません"))?;
    decode(&pack, &outer_vector)
}

/// 引数は、保存先、値、設定、データを埋め込む画像。保存先がファイル名でなくても、データパックそのものを返す。
fn save(call: &Call) -> Result<Value> {
    call.require(2)?;
    let option = |name: &str| option(call, 2, name);
    let int = |name: &str| option(name).map_or(Ok(0), |value| value.int());
    let options = Options {
        seed: int("seed")? as u32,
        is_compressed: option("compress").is_some_and(|method| method.truthy()),
        cipher: int("cryptmode")? as u16,
        vector: key_material(option("iv")),
        outer_vector: key_material(option("outeriv")),
    };
    let pack = encode(call.arg(1), &options)?;
    if let Value::String(name) = call.arg(0) {
        let picture = call
            .given(3)
            .filter(|source| !source.is_void())
            .map(read)
            .transpose()?;
        let unknown = || Error::message("データパックを埋め込めない形式の画像です");
        let embedded = picture
            .map(|picture| picture::embed(&picture, &pack).ok_or_else(unknown))
            .transpose()?;
        engine()
            .storage
            .borrow_mut()
            .write(&name.to_string(), embedded.as_ref().unwrap_or(&pack))?;
    }
    Ok(Value::Octet(pack.into()))
}

/// 値の中身から要約値を作る。4 つ目の引数が 1 なら 64 ビット、省略すると 32 ビットになる。
fn digest(call: &Call) -> Result<Value> {
    call.require(1)?;
    let mut writer = Writer {
        bytes: Vec::new(),
        checker: None,
    };
    writer.value(call.arg(0))?;
    writer.value(call.arg(2))?;
    let seed = call.get_or::<i64>(1, 0)? as u32;
    Ok(match call.get_or(3, 0)? {
        0 => i64::from(XxHash32::oneshot(seed, &writer.bytes)),
        1 => {
            let mut hasher = Blake2sMac::<U8>::new_from_slice(&seed.to_le_bytes()).map_err(|_| broken())?;
            hasher.update(&writer.bytes);
            i64::from_le_bytes(hasher.finalize().into_bytes().into())
        }
        _ => return Err(Error::message("対応していない要約方法です")),
    }
    .into())
}

/// レイヤーの画像を、PNG か JPEG のオクテット列にする。
fn encode_picture(call: &Call) -> Result<Value> {
    call.require(2)?;
    let layer = call
        .arg(0)
        .object()?
        .native::<Layer>()
        .ok_or(Error::InvalidObject)?;
    let image = layer.image().ok_or_else(|| Error::message("画像がありません"))?;
    let format = call.get::<String>(1)?.to_ascii_lowercase();
    let image: &Bitmap = &image;
    let bytes = match format.trim_start_matches('.') {
        "jpg" | "jpeg" => {
            let quality = match call.arg(2) {
                Value::Integer(quality) => (*quality).clamp(1, 100) as u8,
                _ => DEFAULT_QUALITY,
            };
            // 高い品質では、色も間引かない。
            let subsampling = if quality < 90 { 0 } else { 2 };
            encode_jpeg(
                image,
                &JpegOptions {
                    quality,
                    subsampling,
                    is_progressive: false,
                },
            )?
        }
        _ => encode_png(image, call.get_or(3, 3)? == 4)?,
    };
    Ok(Value::Octet(bytes.into()))
}

pub fn register(global: &Object) {
    ClassBuilder::extend(global, "Scripts")
        .static_method("loadDataPack", load)
        .static_method("saveDataPack", save)
        .static_method("makeDataPackDigest", digest)
        .static_method("makeDataPackThumb", encode_picture);
    ClassBuilder::extend(global, "Storages")
        .static_method("loadOctet", |call| {
            Ok(Value::Octet(
                engine()
                    .storage
                    .borrow_mut()
                    .read(&call.get::<String>(0)?)?
                    .into(),
            ))
        })
        .static_method("saveOctet", |call| match call.arg(1) {
            Value::Octet(bytes) => {
                engine()
                    .storage
                    .borrow_mut()
                    .write(&call.get::<String>(0)?, bytes)?;
                Ok(Value::Void)
            }
            other => Err(Error::message(format!(
                "{} はオクテット列ではありません",
                other.type_name()
            ))),
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        let inner = Object::array((0..3000).map(|index| Value::Integer(index * 7)).collect());
        let dictionary = Object::dictionary();
        dictionary.define("名前", "ハチロク".into());
        dictionary.define("空", Value::Void);
        dictionary.define("無", Value::NULL);
        dictionary.define("実数", Value::Real(0.5));
        dictionary.define("並び", inner.into());
        dictionary.define("列", Value::Octet(vec![1, 2, 3].into()));
        dictionary.into()
    }

    #[test]
    fn restores_saved_values() {
        for (is_compressed, cipher, outer_vector) in [
            (false, 0, vec![]),
            (true, 0, vec![]),
            (true, 1, vec![]),
            (false, 6, vec![1, 2, 3]),
        ] {
            let options = Options {
                seed: 0x1234_5678,
                is_compressed,
                cipher,
                vector: key_material(Some("題名".into())),
                outer_vector,
            };
            let bytes = encode(&sample(), &options).unwrap();
            let restored = decode(&bytes, &options.outer_vector).unwrap();
            let restored = restored.object().unwrap();
            assert_eq!(
                restored.get("名前").unwrap().string().unwrap().to_string(),
                "ハチロク"
            );
            assert!(matches!(restored.get("無").unwrap(), Value::Object(None, _)));
            assert_eq!(
                restored
                    .get("並び")
                    .unwrap()
                    .object()
                    .unwrap()
                    .items()
                    .unwrap()
                    .borrow()[2999]
                    .int()
                    .unwrap(),
                20993
            );
            assert_eq!(encode(&restored.clone().into(), &options).unwrap(), bytes);
        }
    }

    /// 原作の `PackinOne.dll` が書いたものの要約値と比べる。
    #[test]
    fn encrypts_like_the_original() {
        let numbers = Object::array((0..3000).map(|index| Value::Integer(index * 7)).collect());
        let digests = (1..=6).map(|cipher| {
            let options = Options {
                cipher,
                vector: key_material(Some("iv".into())),
                ..Options::default()
            };
            XxHash32::oneshot(0, &encode(&numbers.clone().into(), &options).unwrap())
        });
        assert_eq!(
            digests.collect::<Vec<_>>(),
            [
                0xfaaa_7251,
                0x474e_22f0,
                0x3af9_764a,
                0x248d_148f,
                0x18db_b4ed,
                0xe394_b4f8
            ]
        );
    }

    #[test]
    fn rejects_broken_data() {
        let mut bytes = encode(&sample(), &Options::default()).unwrap();
        bytes[17] ^= 1;
        assert!(decode(&bytes, &[]).is_err());
    }
}
