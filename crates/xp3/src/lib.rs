//! XP3 アーカイブを、展開先を作らずに読む。

mod archive;
mod cipher;
mod index;
mod positioned;
mod stream;

pub use archive::Archive;
pub use cipher::{Cipher, Decryptor};
pub use index::{Entry, Segment};
pub use stream::EntryReader;
