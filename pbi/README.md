# Product Backlog (`orono-tiny-rs`)

本ディレクトリは [設計書](../docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md) を縦切り（Vertical Slice）・BDD 受入シナリオ・Outside-In TDD 戦略つきで分解した PBI 台帳です。各 PBI は `pbi-create-bdd` 規約に従います。

## バックログ一覧（実施予定順）

| 順序 | ID / ファイル | 概要 | 種別 | 依存 | RICE 優先度 | SP | 状態 |
|---|---|---|---|---|---|---|---|
| 01 | [2026-12-12-01-feat-crate-skeleton-and-ci.md](2026-12-12-01-feat-crate-skeleton-and-ci.md) | クレート骨組み・公開 API 型定義・feature 設計・CI 基盤 | feat | なし | High (基盤) | 3 | DONE |
| 02 | [2026-12-12-02-feat-int8-runtime-spike.md](2026-12-12-02-feat-int8-runtime-spike.md) | Phase 0 スパイク: INT8 ONNX 演算子検査・`tract-onnx` 実行検証・Python パリティ比較 | feat (Spike) | 01 | Highest (ゲート) | 5 | DONE |
| 03 | [2026-12-12-03-feat-model-bundle-loader-sha256.md](2026-12-12-03-feat-model-bundle-loader-sha256.md) | オフラインモデルローダ（`from_dir`/`from_bytes`）・SHA-256 検証・`vocab.json` パーサ | feat | 01 | High | 3 | READY |
| 04 | [2026-12-12-04-feat-koume-line-detection-pipeline.md](2026-12-12-04-feat-koume-line-detection-pipeline.md) | Koume 行検出前処理・後処理の純 Rust 実装（Letterbox/PSE/輪郭/回転 quad/書字方向） | feat | 01 | High | 8 | READY |
| 05 | [2026-12-12-05-feat-kibinago-line-recognition-pipeline.md](2026-12-12-05-feat-kibinago-line-recognition-pipeline.md) | Kibinago 縦横認識前処理・後処理の純 Rust 実装（射影変換/16px パディング/CTC+信頼度） | feat | 01, 03 | High | 5 | READY |
| 06 | [2026-12-12-06-feat-runtime-backends-and-e2e-ocr.md](2026-12-12-06-feat-runtime-backends-and-e2e-ocr.md) | 推論バックエンド本実装（`tract` / 任意 `ort`）と `OronoOcr` E2E 統合 | feat | 02, 03, 04, 05 | High | 8 | BLOCKED (03, 04, 05) |
| 07 | [2026-12-12-07-feat-optional-hf-model-download.md](2026-12-12-07-feat-optional-hf-model-download.md) | 任意 `download` feature（純 Rust HTTP/TLS、HF 固定リビジョン取得＋SHA-256 検証） | feat | 03 | Medium | 5 | READY |
| 08 | [2026-12-12-08-feat-ppocrv6-eval-harness.md](2026-12-12-08-feat-ppocrv6-eval-harness.md) | 合成＋ローカル実スキャン評価ハーネスと PP-OCRv6 精度・速度・ルビ比較レポート | feat | 06 | High | 5 | BLOCKED (06) |
| 09 | [2026-12-12-09-feat-public-release-and-pdfukei-guide.md](2026-12-12-09-feat-public-release-and-pdfukei-guide.md) | `github.com/armaniacs/orono-tiny-rs` 初回公開チェックリストと `pdfukei` アダプタ連携ガイド | feat | 06, 08 | Medium | 3 | BLOCKED (08) |

## 依存関係と並列化の目安

```text
01 (骨組み・CI)
 ├── 02 (Phase 0 スパイク: ランタイム決定ゲート) ──┐
 ├── 03 (モデルローダ・SHA-256・vocab) ─────────┼── 06 (バックエンド本実装 & E2E) ── 08 (PP-OCRv6 評価) ── 09 (公開・pdfukei 連携)
 │    ├── 05 (Kibinago 前処理・後処理) ─────────┤
 │    └── 07 (任意 download feature)
 └── 04 (Koume 前処理・後処理) ─────────────────┘
```

- **最初に実施**: `01` → `02`（`02` のスパイク結果で `06` のランタイム実装方針を確定する）
- **並列可能**: `03`・`04` は `01` 完了後に並列着手可能。`05`・`07` は `03` 完了後に並列着手可能。

## 完了時のアーカイブ運用

各 PBI が Definition of Done を満たして完了したら、本台帳のステータスを `DONE` に更新するか、運用ポリシーに従ってアーカイブディレクトリへ移動します。
