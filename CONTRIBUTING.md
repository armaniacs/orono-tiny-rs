# Contributing to orono-tiny-rs

`orono-tiny-rs` へのコントリビューションを歓迎します。作業を始める前に [設計書](docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md) と [AGENTS.md](AGENTS.md) を確認してください。

## 開発方針

- **既定ビルドの純 Rust 維持**: デフォルト feature でネイティブ依存（C/C++、OpenCV、ONNX Runtime 等）を必要としない構成を保ちます。
- **PBI と TDD**: バックログは `pbi/` に管理しています。新機能・修正は BDD シナリオと自動テストを伴う縦切りで実装してください。
- **品質チェック**（コード実装後）

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## ビルド生成物の削除

コンパイルで生成した Cargo の成果物（共有 target ディレクトリ内の `orono-tiny` 分を含む）と、
`eval-local/` 配下のコンパイル済み評価バイナリをまとめて削除する場合は次を実行します。
モデル、評価データセット、比較結果の JSON / Markdown は残ります。

```sh
make clean
```

## リポジトリに含めてはいけないもの

- モデル重みバイナリ（`.onnx`、`.safetensors` 等）
- 個人情報・機密情報・著作権処理されていない実スキャン PDF や画像
- API キー、トークン、ローカル環境ファイル（`.env` 等）

バグ再現や精度報告で画像が必要な場合は、権利クリアな合成画像を使用してください。

## ライセンス

明示的に別段の記載がない限り、本リポジトリへ提出されたコントリビューションは `MIT OR Apache-2.0` のデュアルライセンスで提供されるものとします（Apache-2.0 第 5 条に準拠）。
