//! 本体の関数の署名から、引数の大きさを調べる。

/// 本体の関数 (`型 ::名前(引数)`) が取り除く引数のバイト数。ほかの形なら `None`。
///
/// すべて `__stdcall` なので、呼ばれた側が署名のとおりに取り除く。
pub fn argument_size(signature: &str) -> Option<u32> {
    let (_, rest) = signature.split_once(" ::")?;
    let (_, parameters) = rest.split_once('(')?;
    let (parameters, _) = parameters.rsplit_once(')')?;
    let size = parameters
        .split(',')
        .map(str::trim)
        .filter(|parameter| !matches!(*parameter, "" | "void"))
        .map(|parameter| match parameter {
            "tjs_int64" | "tjs_uint64" | "tjs_real" | "double" => 8,
            _ => 4,
        })
        .sum();
    Some(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_argument_bytes() {
        let size = argument_size("void ::F(const ttstr &,void *,tjs_int64,bool,tjs_real)");
        assert_eq!(size, Some(28));
        assert_eq!(argument_size("tjs_uint64 ::G()"), Some(0));
        assert_eq!(argument_size("void tTJSVariant::Clear()"), None);
    }
}
