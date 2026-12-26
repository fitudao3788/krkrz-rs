# vendored wmv-decoder

[crates.io の wmv-decoder 0.2.0](https://crates.io/crates/wmv-decoder/0.2.0) (MPL-2.0、https://github.com/xmoezzz/siglus_rs) の `src` を置き、次の変更を加えました。
変更したファイルも MPL-2.0 のままです。

| ファイル | 変更 |
| --- | --- |
| `Cargo.toml`、`src/lib.rs` | コマンド (`src/bin`) と C 向けの窓口 (`src/ffi.rs`) を除く |
| `src/bitreader.rs` | 64 ビットずつ読む形に書き直して高速化 |
| `src/vlc_tree.rs` | 短い符号を表引きにして高速化 |
| `src/na_simple_idct.rs` | 8×8 の列の計算を、並列化されやすい形に変更 |
| `src/decoder.rs` | 画素の書き込みを 1 行単位にし、参照する画像の複製を省く |

結果が変わっていないことは、`video-compare` で OS の復号と比べて確かめられます。
