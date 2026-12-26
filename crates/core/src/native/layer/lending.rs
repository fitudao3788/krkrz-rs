//! レイヤーの画素を、番地で読み書きするプラグインに貸す。

use std::rc::Rc;

use krkrz_tjs2::Result;

use super::Layer;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Plane {
    /// 色と不透明度。
    Main,
    /// 領域画像。
    Province,
}

pub trait PixelLender {
    /// 画素の写しを置いた番地を返す。`for_write` なら、書き換えられた画素をあとでレイヤーに戻す。
    fn lend(&self, layer: &Rc<Layer>, plane: Plane, for_write: bool) -> Result<u32>;
}
