/// ファイルごとの復号処理を作る。
pub trait Cipher: Send + Sync {
    /// `hash` は索引の `adlr` に記録された値。
    fn decryptor(&self, hash: u32) -> Box<dyn Decryptor>;

    /// 索引に保護の印がないファイルにも掛けるか。
    fn applies_to_all(&self) -> bool {
        false
    }
}

/// 任意の位置から復号できる処理。
pub trait Decryptor: Send {
    /// `offset` は `data` の先頭の、ファイル内での位置。
    fn decrypt(&self, offset: u64, data: &mut [u8]);
}
