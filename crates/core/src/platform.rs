//! OS に任せる処理の窓口。

use std::{path::PathBuf, sync::Arc};

use krkrz_audio::{Mixer, ReadSeek, Track};
use krkrz_graphics::{Bitmap, Blend, Method, Rect, blend::blend_row};

pub use crate::native::window::Phase;
use crate::registry;

/// ウィンドウや入力装置からの通知。座標はウィンドウの内側での位置。
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    MouseMove {
        x: i32,
        y: i32,
    },
    MouseDown {
        x: i32,
        y: i32,
        button: MouseButton,
    },
    MouseUp {
        x: i32,
        y: i32,
        button: MouseButton,
    },
    MouseLeave,
    Wheel {
        x: i32,
        y: i32,
        delta: i32,
    },
    KeyDown {
        key: u16,
        repeat: bool,
    },
    KeyUp {
        key: u16,
    },
    /// 確定した文字。
    KeyPress {
        text: String,
    },
    /// 日本語入力で、変換が終わっていない文字。
    Compose {
        text: String,
    },
    Activate(bool),
    Resize {
        width: i32,
        height: i32,
    },
    /// 指で触れた。
    Touch {
        phase: Phase,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        id: i64,
    },
    /// 利用者がファイルをウィンドウに落とした。
    FileDrop(Vec<PathBuf>),
    /// 利用者が、指の操作でメニューを呼び出した。
    OpenMenu,
    /// アプリが裏に回る。次の `Platform::wait` は、表に戻るまで返らない。
    Suspend,
    /// 利用者がウィンドウを閉じようとした。
    Close,
    /// スマートフォンの「戻る」。開いているメニューや入力欄があれば閉じ、なければ `Close` と同じ。
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// 画素が `0xAARRGGBB` の画像。
#[derive(Clone, Default)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Arc<Vec<u32>>,
}

impl Picture {
    /// 透明な部分のある画像を、左上をそろえて重ねる。
    pub fn stacked(below: Option<Self>, above: Option<Self>) -> Option<Self> {
        const TRANSLUCENT: Blend = Blend::new(Method::AlphaOnAlpha, 255, false);
        let (Some(below), Some(above)) = (&below, &above) else {
            return above.or(below);
        };
        let (width, height) = (below.width.max(above.width), below.height.max(above.height));
        let mut pixels = vec![0; width * height];
        for picture in [below, above] {
            let rows = picture.pixels.chunks_exact(picture.width.max(1));
            for (row, target) in rows.zip(pixels.chunks_exact_mut(width.max(1))) {
                for (pixel, target) in row.iter().zip(target) {
                    match pixel >> 24 {
                        0 => {}
                        255 => *target = *pixel,
                        _ => blend_row(std::slice::from_mut(target), &[*pixel], TRANSLUCENT),
                    }
                }
            }
        }
        Some(Self {
            width,
            height,
            pixels: pixels.into(),
        })
    }
}

impl From<&Bitmap> for Picture {
    fn from(bitmap: &Bitmap) -> Self {
        Self {
            width: bitmap.width() as usize,
            height: bitmap.height() as usize,
            pixels: bitmap.shared_pixels(),
        }
    }
}

/// ゲームの画像を、画面に出すときの大きさ。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    /// 画像の 1 画素を、画面の何画素で表すか。
    pub scale: f64,
    /// 利用者が OS で選んだ、文字などの拡大率。
    pub density: f64,
    /// 画面からはみ出して見えない部分の、左と上の画素数。右と下にも同じだけある。
    pub cropped: (i32, i32),
}

impl Default for Display {
    fn default() -> Self {
        Self {
            scale: 1.0,
            density: 1.0,
            cropped: (0, 0),
        }
    }
}

impl Display {
    /// `picture` の大きさの画像のうち、画面に見える部分の大きさ。
    pub fn visible_size(self, picture: (i32, i32)) -> (i32, i32) {
        let length =
            |length: i32, cropped: i32| (f64::from(length) * self.scale).round() as i32 - cropped * 2;
        (
            length(picture.0, self.cropped.0),
            length(picture.1, self.cropped.1),
        )
    }

    /// 画像の画素の中央が、見える部分の左上から数えて、画面のどの画素にあるか。
    pub fn position(self, (x, y): (i32, i32)) -> (i32, i32) {
        let place = |at: i32, cropped: i32| ((f64::from(at) + 0.5) * self.scale).floor() as i32 - cropped;
        (place(x, self.cropped.0), place(y, self.cropped.1))
    }
}

/// 画面に出す 1 コマ。メニューは、ゲームの画像の大きさによらず、画面の画素の細かさで描く。
#[derive(Clone, Default)]
pub struct Frame {
    pub game: Picture,
    /// ゲームの画像のすぐ上に置くメニューバー。入力の位置では `y` が負の部分になる。
    pub bar: Option<Picture>,
    /// ゲームの画像の、見える部分の左上に合わせて重ねる、透明な部分のある画像。
    pub overlay: Option<Picture>,
}

impl Frame {
    /// 画面に出したときと同じ、1 枚の画像。
    pub fn joined(&self, display: Display) -> Bitmap {
        let (width, height) = display.visible_size((self.game.width as i32, self.game.height as i32));
        let (width, height) = (width.max(0) as usize, height.max(0) as usize);
        let bar_height = self.bar.as_ref().map_or(0, |bar| bar.height);
        let mut pixels = Vec::with_capacity(width * (height + bar_height));
        let at = |picture: &Picture, x: usize, y: usize| {
            (x < picture.width && y < picture.height).then(|| picture.pixels[y * picture.width + x])
        };
        if let Some(bar) = &self.bar {
            pixels.extend(
                (0..bar_height * width).map(|index| at(bar, index % width, index / width).unwrap_or(0)),
            );
        }
        let source = |position: usize, size: usize, limit: usize, cropped: i32| {
            let cropped = cropped.max(0) as usize;
            (position + cropped) * size / (limit + cropped * 2)
        };
        for y in 0..height {
            let row = source(y, self.game.height, height, display.cropped.1);
            pixels.extend((0..width).map(|x| {
                let covering = self.overlay.as_ref().and_then(|overlay| at(overlay, x, y));
                covering
                    .filter(|color| color >> 24 != 0)
                    .or_else(|| {
                        let column = source(x, self.game.width, width, display.cropped.0);
                        at(&self.game, column, row)
                    })
                    .unwrap_or(0)
            }));
        }
        Bitmap::from_pixels(width as i32, (height + bar_height) as i32, pixels)
    }
}

/// 画面いっぱいに広げるときの、画像の大きさの決め方。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zoom {
    /// 0 なら画像の全体が見え、1 なら余白がなくなる。
    Between(f64),
    /// 画面の大きさによらない倍率。
    Fixed(f64),
}

impl Default for Zoom {
    fn default() -> Self {
        Self::Between(0.0)
    }
}

/// 画像を拡大する方法。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Enlarging {
    pub is_smooth: bool,
    pub full_screen: Zoom,
    pub maximized: Zoom,
}

impl Default for Enlarging {
    fn default() -> Self {
        Self {
            is_smooth: true,
            full_screen: Zoom::default(),
            maximized: Zoom::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum WindowChange {
    Title(String),
    InnerSize {
        width: i32,
        height: i32,
    },
    FullScreen(bool),
    Maximized(bool),
    Minimized,
    /// ほかのプログラムのウィンドウより、いつも手前に置く。
    StaysOnTop(bool),
    /// 利用者がウィンドウの大きさを変えられるかどうか。
    Resizable(bool),
    Enlarging(Enlarging),
    Visible(bool),
    Cursor(CursorShape),
    CursorPosition {
        x: i32,
        y: i32,
    },
    /// 指の操作でメニューを呼び出せるかどうか。
    OffersMenu(bool),
    /// 利用者がウィンドウをつかんで動かし始める。
    BeginMove,
    /// 文字を入力している場所。`None` なら入力しない。
    TextInput(Option<Rect>),
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum CursorShape {
    #[default]
    Arrow,
    Hidden,
    Hand,
    Text,
    Wait,
    Move,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Question {
    /// 知らせるだけで、答えは使わない。
    Inform,
    YesNo,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct VideoInfo {
    pub width: i32,
    pub height: i32,
    pub frames_per_second: f64,
    pub milliseconds: u64,
}

/// 動画の復号。先頭から順に読む。
pub trait VideoDecoder {
    fn info(&self) -> VideoInfo;
    /// 次の画像と、それを表示する時刻 (ミリ秒)。終わりなら `None`。
    fn read(&mut self) -> Option<(u64, Bitmap)>;
    fn seek(&mut self, milliseconds: u64);
    /// 音声があれば、最初に 1 度だけ取り出せる。
    fn take_audio(&mut self) -> Option<Track>;
}

/// ファイルを選んでもらうときの条件。
#[derive(Clone, Debug, Default)]
pub struct FileRequest {
    pub title: String,
    pub folder: Option<PathBuf>,
    pub name: String,
    /// 種類の説明と、拡張子。拡張子がなければ、すべてのファイル。
    pub filters: Vec<(String, Vec<String>)>,
    /// 省かれたときに補う拡張子。
    pub extension: String,
    pub is_save: bool,
}

/// 文章を読み上げる声。
#[derive(Clone, Debug)]
pub struct Voice {
    pub id: String,
    pub name: String,
    /// 16 進数で書いた言語の番号。日本語は `411`。
    pub language: String,
}

pub trait Platform {
    /// 知らせや質問に答える利用者がいるかどうか。
    fn has_user(&self) -> bool {
        true
    }
    /// フォルダーをたどってファイルを選ぶときの、始まりの場所。たどれない機種では空。
    fn file_roots(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    /// OS の画面でファイルを選んでもらう。選ばなければ `None`。
    fn select_file(&self, _request: &FileRequest) -> Option<PathBuf> {
        None
    }
    /// Windows のレジストリの値。なければ `None`。
    fn read_registry(&self, _place: registry::Place) -> Option<registry::Data> {
        None
    }
    /// 指で操作できる装置の種類。`System.touchDevice` の値。
    fn touch_device(&self) -> i64 {
        0
    }
    /// 画面を指で操作する装置かどうか。
    fn is_touch_screen(&self) -> bool {
        const INTEGRATED_TOUCH: i64 = 0x01;
        self.touch_device() & INTEGRATED_TOUCH != 0
    }
    /// 対応していない形式ならエラー。
    fn open_video(&self, _source: Box<dyn ReadSeek>) -> Result<Box<dyn VideoDecoder>, String> {
        Err("動画には対応していません".into())
    }
    /// 音声の出力先。
    fn mixer(&self) -> Arc<Mixer>;
    /// 起動してからのミリ秒。
    fn now(&self) -> u64;
    /// 次の画面更新まで待ち、その間の入力を返す。
    fn wait(&self) -> Vec<Input>;
    fn present(&self, frame: &Frame);
    fn display(&self) -> Display {
        Display::default()
    }
    fn change_window(&self, change: WindowChange);
    /// 1 秒間に画面を更新する回数の上限。`None` なら、画面に合わせる。
    fn limit_frame_rate(&self, _limit: Option<f64>) {}
    /// 今のゲームが終わったら、`arguments` を加えて初めから動かす。できなければ偽を返す。
    fn restart(&self, _arguments: &str) -> bool {
        false
    }
    /// 文章を読み上げられる声。初めのものが、標準の声。
    fn voices(&self) -> Vec<Voice> {
        Vec::new()
    }
    /// `voice` で `text` を読む声を、WAV ファイルの中身で返す。`is_marked_up` なら `text` は XML。
    fn speak(&self, _voice: &str, _text: &str, _is_marked_up: bool) -> Result<Vec<u8>, String> {
        Err("音声合成には対応していません".into())
    }
    fn log(&self, line: &str);
    /// ゲームの画面に描けないときに、OS の画面で見せる。
    fn ask(&self, question: Question, text: &str, caption: &str) -> bool;
    fn screen_size(&self) -> (i32, i32);
    /// 押されているキー。仮想キーコードで表す。
    fn is_key_down(&self, key: u16) -> bool;
    fn cursor_position(&self) -> (i32, i32);
    fn open_url(&self, url: &str);
    fn clipboard_text(&self) -> Option<String>;
    fn set_clipboard_text(&self, text: &str);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_menu_with_enlarged_game() {
        let picture = |width, height, colors: &[u32]| {
            Picture::from(&Bitmap::from_pixels(width, height, colors.to_vec()))
        };
        let frame = Frame {
            game: picture(2, 1, &[1, 2]),
            bar: Some(picture(4, 1, &[9; 4])),
            overlay: Some(picture(1, 1, &[0xff00_0007])),
        };
        let display = Display {
            scale: 2.0,
            ..Display::default()
        };
        let joined = frame.joined(display);
        assert_eq!((joined.width(), joined.height()), (4, 3));
        assert_eq!(joined.pixels(), [9, 9, 9, 9, 0xff00_0007, 1, 2, 2, 1, 1, 2, 2]);
        assert_eq!(display.position((3, -1)), (7, -1));

        let cropped = Display {
            cropped: (1, 0),
            ..display
        };
        assert_eq!(cropped.visible_size((2, 1)), (2, 2));
        assert_eq!(cropped.position((1, 0)), (2, 1));
        let game = Frame {
            game: frame.game,
            ..Frame::default()
        };
        assert_eq!(game.joined(cropped).pixels(), [1, 2, 1, 2]);
    }

    #[test]
    fn stacks_pictures() {
        let below = Picture::from(&Bitmap::new(2, 1, 0xff00_0001));
        let mut above = Bitmap::new(1, 2, 0xff00_0002);
        above.pixels_mut()[0] = 0;
        let stacked = Picture::stacked(Some(below), Some(Picture::from(&above))).unwrap();
        assert_eq!((stacked.width, stacked.height), (2, 2));
        assert_eq!(*stacked.pixels, [0xff00_0001, 0xff00_0001, 0xff00_0002, 0]);
    }
}
