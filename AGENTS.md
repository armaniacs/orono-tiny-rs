# AGENTS.md

`orono-tiny-rs` リポジトリで作業する AI エージェントおよび開発者向けの運用規約です。

## プロジェクト概要

- **目的**: 日本語縦横混在 OCR モデル群 [Mori-kamiyama/orono-tiny](https://huggingface.co/Mori-kamiyama/orono-tiny) の独立 Rust クレート実装（クレート名予定: `orono-tiny`、公開先: `https://github.com/armaniacs/orono-tiny-rs`）。
- **設計書**: `docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md`
- **バックログ**: `pbi/README.md` および `pbi/YYYY-MM-DD-NN-<type>-<slug>.md`
- **上流参照実装**: `https://github.com/Mori-kamiyama/orono-ocr`（特に OpenCV 非依存の純 JS 実装 `packages/orono-ocr-web/src/*.mjs` と入出力契約 `packages/orono-ocr-web/test/fixtures/onnx-io-contract.json`）

## 絶対に守る制約

1. **既定ビルドは純 Rust を維持する**
   - `cargo build` / `cargo test`（デフォルト feature）は C/C++・OpenCV・ONNX Runtime 等のネイティブ依存なしで通ること。
   - ネイティブ依存（`ort` など）やネットワーク機能（`download`）は必ず Cargo feature で任意化する。
   - `download` feature でも OpenSSL 等のシステム TLS 依存は避け、純 Rust（`ureq` + `rustls` 等）を使う。
2. **秘密情報・個人データ・実スキャン画像・モデルバイナリをコミットしない**
   - `.onnx` モデル、実務 PDF、個人データを含むスキャン画像、API キー、トークンを絶対に git 管理下へ置かない。
   - 評価用の実スキャン画像は `eval-local/`（`.gitignore` 対象）またはリポジトリ外のパスにのみ配置する。
   - ローカルエージェント用 `skills/` ディレクトリは `.gitignore` 対象であり、コミットしない。
3. **ライセンス衛生を守る**
   - 本リポジトリのライセンスは `MIT OR Apache-2.0`。商用利用に支障のある依存クレートや GPL/AGPL コードを入れない。
   - 読み順整序（NDLOCR-Lite ブロック XY-cut は CC BY 4.0、Koruri は 26.92 MB）は本クレートのスコープ外。取り込まない。
   - 上流アルゴリズム（特に `orono-ocr-web` 由来の OpenCV 4.11 数値規約移植など）を参照・移植した場合は `NOTICE` の帰属を維持する。
4. **事実と推測を混ぜない**
   - モデルのテンソル仕様、演算子対応、精度・速度の数値は必ず実測・一次情報で裏取りし、未検証事項を「対応済み」「保証済み」と主張しない。

## 開発プロセス

- **PBI 駆動 + Outside-In TDD**: 着手前に `pbi/README.md` と対象 PBI の BDD シナリオ・受け入れ基準・実装者向け注記を確認し、Red → Green → Refactor のサイクルで進める。
- **Phase 0 スパイク優先**: 本実装（PBI-006）に入る前に、必ず PBI-002（INT8 ONNX 演算子検査・`tract-onnx` 検証・Python `onnxruntime` 数値パリティ確認）を完了させ、ランタイム選定結果を `docs/adr/` または設計書へ記録する。
- **公開 API の独立性**: `pdfukei` の内部トレイト（`OcrBackend` 等）を本クレートへ持ち込まない。公開型は `image::DynamicImage` 入力・自前型（`Orientation`, `DetectedLine`, `TextLine`, `OronoConfig`, `OronoError`）を維持する。
- **コミット規律**: 対象ファイルを個別に `git add` し、意図が分かるコミットメッセージを作成する。ユーザーの明示的な指示なしに `git push` やパブリック公開操作を行わない。
- **長時間ジョブの進捗報告**: バックグラウンド処理や時間のかかる処理（学習、評価、ビルド、大規模なテスト、データ生成など）は、10 分ごとに進捗を報告する。報告には、ジョブ開始時刻、報告時刻、完了予定時刻（推定）を必ず含める。

## 想定検証コマンド（PBI-001 実装後）

```sh
# 既定（純 Rust）のビルド・テスト・リント
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test

# feature 組み合わせ確認
cargo check --no-default-features
cargo check --features download
# ort feature は対応環境でのみ確認
cargo check --features ort
```
