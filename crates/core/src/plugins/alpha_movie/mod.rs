//! `AlphaMovie.dll`。透明度を持つ動画 (AMV) を、1 フレームずつレイヤーに描く。

mod jpeg;

use std::{
    cell::{Cell, RefCell},
    io::{Read, Seek, SeekFrom},
    rc::Rc,
};

use krkrz_graphics::Bitmap;
use krkrz_tjs2::{Call, ClassBuilder, Error, Native, Object, Result, Value};

use self::jpeg::{Component, Quantization, Tables};
use crate::{engine::engine, native::layer::Layer, storage::ReadSeek};

const HEADER_SIZE: usize = 0x28;

struct Frame {
    position: u64,
    number: u32,
}

struct Movie {
    file: Box<dyn ReadSeek>,
    frames: Vec<Frame>,
    size: (u16, u16),
    /// 1 秒は `rate / scale` フレーム。
    scale: u32,
    rate: u32,
    /// 明るさ、色、不透明度の順。
    quantizations: [Quantization; 3],
    /// 不透明度は、JPEG ではなく zlib で縮めてある。
    has_packed_alpha: bool,
    tables: Tables,
}

/// 大きさは 0 のこともある。
struct Picture {
    left: i32,
    top: i32,
    image: Option<Bitmap>,
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn half(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn broken() -> Error {
    Error::message("AlphaMovie の動画ではないか、内容が壊れています")
}

impl Movie {
    fn open(mut file: Box<dyn ReadSeek>) -> Result<Self> {
        let mut header = [0; HEADER_SIZE];
        file.read_exact(&mut header)?;
        let (header_size, count) = (word(&header, 0x0c), word(&header, 0x14));
        let has_packed_alpha = word(&header, 0x24) & 1 == 0;
        let table_count = if has_packed_alpha { 2 } else { 3 };
        let is_known = header.starts_with(b"AJPM") && word(&header, 8) == 0 && word(&header, 0x24) & 3 != 0;
        if !is_known || header_size as usize != HEADER_SIZE + table_count * 64 {
            return Err(broken());
        }
        let mut quantizations = [[0; 64]; 3];
        for table in &mut quantizations[..table_count] {
            file.read_exact(table)?;
        }
        let mut position = u64::from(header_size);
        let mut frames = Vec::new();
        for _ in 0..count {
            let mut start = [0; 12];
            file.seek(SeekFrom::Start(position))?;
            file.read_exact(&mut start)?;
            if !start.starts_with(b"FRAM") {
                return Err(broken());
            }
            frames.push(Frame {
                position,
                number: word(&start, 8),
            });
            position += u64::from(word(&start, 4)) + 8;
        }
        if frames.is_empty() {
            return Err(broken());
        }
        Ok(Self {
            file,
            frames,
            size: (half(&header, 0x20), half(&header, 0x22)),
            scale: word(&header, 0x18),
            rate: word(&header, 0x1c),
            quantizations,
            has_packed_alpha,
            tables: Tables::default(),
        })
    }

    fn picture(&mut self, index: usize) -> Result<Picture> {
        self.file.seek(SeekFrom::Start(self.frames[index].position))?;
        let mut start = [0; 8];
        self.file.read_exact(&mut start)?;
        let mut bytes = Vec::new();
        (&mut self.file)
            .take(word(&start, 4).into())
            .read_to_end(&mut bytes)?;
        let body_start = if self.has_packed_alpha { 16 } else { 12 };
        if bytes.len() < body_start {
            return Err(broken());
        }
        let (left, top) = (
            i32::from(half(&bytes, 4) as i16),
            i32::from(half(&bytes, 6) as i16),
        );
        let (width, height) = (usize::from(half(&bytes, 8)), usize::from(half(&bytes, 10)));
        if width % 16 != 0 || height % 16 != 0 {
            return Err(broken());
        }
        if width == 0 || height == 0 {
            return Ok(Picture {
                left,
                top,
                image: None,
            });
        }
        let mut body = &bytes[body_start..];
        let [light, color, opacity] = &self.quantizations;
        let part = |quantization, is_color| Component {
            quantization,
            is_color,
        };
        let mut parts = vec![part(color, true), part(color, true), part(light, false)];
        let mut alpha = None;
        if self.has_packed_alpha {
            let packed = body.split_off(..word(&bytes, 12) as usize).ok_or_else(broken)?;
            let mut levels = Vec::new();
            let read = flate2::read::ZlibDecoder::new(packed).read_to_end(&mut levels);
            // 壊れた不透明度は、不透明とみなす。
            alpha = Some(if read.is_ok() && levels.len() == width * height {
                levels
            } else {
                vec![255; width * height]
            });
        } else {
            parts.push(part(opacity, false));
        }
        let mut planes = jpeg::decode(&self.tables, body, width, height, &parts);
        let alpha = alpha
            .or_else(|| planes.pop().map(|plane| plane.pixels))
            .unwrap_or_default();
        let mut pixels = Vec::with_capacity(width * height);
        for (index, (light, alpha)) in planes[2].pixels.iter().zip(alpha).enumerate() {
            let near = index / width / 2 * (width / 2) + index % width / 2;
            let (blue, red) = (
                i32::from(planes[0].pixels[near]) - 128,
                i32::from(planes[1].pixels[near]) - 128,
            );
            let light = i32::from(*light);
            let level = |change: i32| (light + ((change + 32768) >> 16)).clamp(0, 255) as u8;
            pixels.push(u32::from_le_bytes([
                level(116_130 * blue),
                level(-22_554 * blue - 46_802 * red),
                level(91_881 * red),
                alpha,
            ]));
        }
        Ok(Picture {
            left,
            top,
            image: Some(Bitmap::from_pixels(width as i32, height as i32, pixels)),
        })
    }
}

#[derive(Default)]
struct Player {
    movie: RefCell<Option<Movie>>,
    /// 次に表示するフレーム。
    frame: Cell<usize>,
    left: Cell<i32>,
    top: Cell<i32>,
    loops: Cell<bool>,
    is_playing: Cell<bool>,
    preload: Cell<i64>,
    next_file: RefCell<Option<String>>,
    next_loops: Cell<bool>,
}

impl Native for Player {
    fn invalidate(&self) {
        self.movie.take();
    }
}

impl Player {
    fn open(&self, name: &str) -> Result<()> {
        self.movie.take();
        self.frame.set(0);
        self.is_playing.set(false);
        let file = engine().storage.borrow_mut().open(name)?;
        self.movie.replace(Some(Movie::open(file)?));
        Ok(())
    }

    fn get(&self, read: impl FnOnce(&Movie) -> i64) -> Value {
        self.movie.borrow().as_ref().map_or(0, read).into()
    }

    fn frame_count(&self) -> usize {
        self.movie.borrow().as_ref().map_or(0, |movie| movie.frames.len())
    }

    /// 次のフレームをレイヤーに描き、その番号を返す。
    fn show_next(&self, layer: &Layer) -> Result<Value> {
        if self.frame.get() >= self.frame_count() {
            if let Some(next) = self.next_file.take() {
                self.open(&next)?;
                self.loops.set(self.next_loops.get());
            } else {
                self.frame.set(if self.loops.get() {
                    0
                } else {
                    self.frame_count().saturating_sub(1)
                });
            }
        }
        let mut movie = self.movie.borrow_mut();
        let movie = movie
            .as_mut()
            .ok_or_else(|| Error::message("AlphaMovie の動画が開かれていません"))?;
        let index = self.frame.get();
        let picture = movie.picture(index)?;
        match &picture.image {
            None => layer.set_size(0, 0)?,
            Some(image) => {
                layer.show_image(image)?;
                layer.set_size(image.width(), image.height())?;
                layer.set_position(self.left.get() + picture.left, self.top.get() + picture.top)?;
            }
        }
        self.frame.set(index + 1);
        Ok(i64::from(movie.frames[index].number).into())
    }
}

fn this(call: &Call) -> Result<Rc<Player>> {
    call.native()
}

pub fn register(global: &Object) {
    macro_rules! property {
        ($builder:expr, $name:literal, $field:ident) => {
            $builder.property(
                $name,
                |call| Ok(this(call)?.$field.get().into()),
                |call| {
                    this(call)?.$field.set(call.get(0)?);
                    Ok(Value::Void)
                },
            )
        };
    }
    let builder = ClassBuilder::new("AlphaMovie", |object| object.attach(Rc::new(Player::default())))
        .constructor(|_| Ok(Value::Void))
        .method("open", |call| {
            this(call)?.open(&call.get::<String>(0)?).map(|()| Value::Void)
        })
        .method("clear", |_| Ok(Value::Void))
        .method("isPlaying", |call| Ok(this(call)?.is_playing.get().into()))
        .method("play", |call| {
            let this = this(call)?;
            this.frame.set(0);
            this.is_playing.set(true);
            Ok(Value::Void)
        })
        .method("stop", |call| {
            this(call)?.is_playing.set(false);
            Ok(Value::Void)
        })
        .method("setPosition", |call| {
            let this = this(call)?;
            this.left.set(call.get(0)?);
            this.top.set(call.get(1)?);
            Ok(Value::Void)
        })
        .method("setNextMovieFile", |call| {
            this(call)?
                .next_file
                .replace(Some(call.get(0)?).filter(|name: &String| !name.is_empty()));
            Ok(Value::Void)
        })
        .method("showNextImage", |call| {
            call.require(1)?;
            let layer = call.arg(0).as_object().and_then(Object::native::<Layer>);
            this(call)?
                .show_next(&*layer.ok_or_else(|| Error::message("描く先のレイヤーを指定してください"))?)
        })
        .getter("numOfFrame", |call| Ok((this(call)?.frame_count() as i64).into()))
        .property(
            "frame",
            |call| Ok((this(call)?.frame.get() as i64).into()),
            |call| {
                let this = this(call)?;
                let last = this.frame_count().saturating_sub(1);
                this.frame.set((call.get::<i64>(0)?.max(0) as usize).min(last));
                Ok(Value::Void)
            },
        )
        .getter("screenWidth", |call| {
            Ok(this(call)?.get(|movie| movie.size.0.into()))
        })
        .getter("screenHeight", |call| {
            Ok(this(call)?.get(|movie| movie.size.1.into()))
        })
        .getter("FPSScale", |call| Ok(this(call)?.get(|movie| movie.scale.into())))
        .getter("FPSRate", |call| Ok(this(call)?.get(|movie| movie.rate.into())));
    let builder = property!(builder, "loop", loops);
    let builder = property!(builder, "nextLoop", next_loops);
    let builder = property!(builder, "preloadSamples", preload);
    let builder = property!(builder, "left", left);
    property!(builder, "top", top).register(global);
}
