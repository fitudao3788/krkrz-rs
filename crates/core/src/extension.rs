//! 別のクレートで作るプラグインとの接点。

use krkrz_tjs2::{Object, Result};

pub use crate::{
    native::layer::{Layer, Options as TransitionOptions, PixelLender, Plane, layer_of},
    plugins::run_script,
    storage::decompress,
};

/// プラグインの持つクラスや関数を、`global` に加える処理。
pub type Register = dyn Fn(&Object) -> Result<()>;

/// `Plugins.link` で読み込まれたときに、クラスなどを登録するもの。
pub struct Plugin {
    /// DLL の、拡張子を除いた小文字の名前。
    pub name: &'static str,
    pub register: Box<Register>,
}

/// ゲームに付いている DLL を読み込む関数。拡張子を除いた小文字の名前を受け取り、DLL がなければ偽を返す。
pub type LibraryLoader = fn(&str) -> Result<bool>;
