# 開発

## 構成

| クレート | 内容 |
|---|---|
| `krkrz-xp3` | XP3 アーカイブの読み込み |
| `krkrz-cxdec` | CxDec 方式の復号 |
| `krkrz-tjs2` | TJS2 のコンパイラーと VM |
| `krkrz-graphics` | 画像の読み込み、合成、変形、格子の描画 |
| `krkrz-audio` | 音声の復号と混合 |
| `krkrz-video` | 動画の再生 |
| `krkrz-psb` | PSB の読み取り |
| `krkrz-core` | スクリプトから見えるクラスとプラグイン。OS に触れる処理は `Platform` を通す |
| `krkrz-emote` | E-mote のプラグイン |
| `krkrz-dll` | DLL プラグインの実行 |
| `krkrz-speech` | テキスト読み上げ (Windows) |
| `krkrz-launcher` | ゲームのフォルダーを開く準備 |
| `krkrz-player` | ウィンドウ、描画、音声、入力。PC 用のプレイヤー |
| `krkrz-android` | Android 用のプレイヤー |
| `krkrz-tools` | 検証用のツール |

## 検証用のツール

| 名前 | 内容 |
|---|---|
| `headless` | 画面を出さずに動かし、進み具合を調べる |
| `viewer` | 画面を出さずに動かし、ブラウザーから操作する |
| `speed-check` | 更新の速さと、コマごとの画面の要約値を記録する |
| `xp3-check` | 全ファイルを復号し、チェックサムと照合する |
| `script-check`、`audio-check`、`video-check` | スクリプト、音声、動画をすべて読めるか確かめる |
| `video-compare` | 自前の動画の復号を、OS の復号と比べる |
| `emote-check` | E-mote のモデルの機能と部品を表示する |
| `tjs` | スクリプトを 1 つ実行する |
| `disassemble` | ゲームのスクリプトの命令を表示する |
| `name-uses` | 指定した名前を使っているスクリプトを探す |
| `scene-values` | 本編のデータで、指定した項目の値を数える |
| `find-text` | 文字列を含むファイルを探す |
| `formats` | アーカイブの中のファイルを分類する |
