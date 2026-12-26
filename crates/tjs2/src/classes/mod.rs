//! 言語に標準で備わるクラス。

pub mod array;
pub mod date;
mod dictionary;
mod exception;
mod math;
pub mod random;
pub mod regexp;

use crate::Object;

pub fn register(global: &Object) {
    dictionary::register(global);
    math::register(global);
    exception::register(global);
    random::register(global);
    regexp::register(global);
    date::register(global);
}
