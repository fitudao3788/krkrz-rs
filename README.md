# krkrz-rs

吉里吉里Z互換エンジンの Rust 実装です。ゲームデータと復号の鍵は含みません。
未対応のものは [ROADMAP.md](ROADMAP.md) を見てください。

## 使い方

    cargo build --release
    target/release/krkrz-player <ゲームのフォルダー>

## 文書

- [PC 版プレイヤー](docs/player.md)
- [Android 版](docs/android.md)
- [DLL プラグイン](docs/dll.md)
- [構成と検証用のツール](docs/development.md)
- [変更履歴](CHANGELOG.md)

## ライセンス

[Apache-2.0](LICENSE)。次のものは、それぞれのライセンスに従います。

- `vendor/eluna` ([変更点](vendor/eluna/UPSTREAM.md)) と `vendor/wmv-decoder` ([変更点](vendor/wmv-decoder/UPSTREAM.md)): MPL-2.0
- 画面の拡大: [AMD FidelityFX Super Resolution 1.0](docs/licenses/fsr.txt)
- 画像の合成などの計算式: [吉里吉里Z](docs/licenses/krkrz.txt) に合わせたもの
- PSD の編集と合成: [wamsoft の psdparse](docs/licenses/psdparse.txt) の移植
