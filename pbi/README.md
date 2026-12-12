# Product Backlog (`orono-tiny-rs`)

本ディレクトリは [設計書](../docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md) を縦切り（Vertical Slice）・BDD 受入シナリオ・Outside-In TDD 戦略つきで分解した PBI 台帳です。各 PBI は `pbi-create-bdd` 規約に従います。

## アクティブバックログ

| 順序 | ID / ファイル | 概要 | 種別 | 依存 | RICE 優先度 | SP | PR | 状態 |
|---|---|---|---|---|---|---|---|---|
| 16 | [2026-12-13-16-feat-line-level-parallelism.md](2026-12-13-16-feat-line-level-parallelism.md) | 行単位並列化（認識＋検出前後処理、`std::thread::scope`、公開API不変） | feat | なし | High（最大の高速化余地） | 8 | - | DONE (レビュー待ち) |
| 17 | [2026-12-13-17-feat-recognizer-frame-bucketing.md](2026-12-13-17-feat-recognizer-frame-bucketing.md) | 認識器フレームバケット統合（推論呼び出し削減、公開API不変） | feat | なし | Medium | 3 | - | DONE (レビュー待ち) |
| 18 | [2026-12-13-18-feat-eliminate-hot-loop-copies.md](2026-12-13-18-feat-eliminate-hot-loop-copies.md) | ホットループのコピー排除（ピークメモリ削減、公開API不変） | feat | なし | Medium（hygiene） | 3 | - | DONE (レビュー待ち) |
| 19 | [2026-12-13-19-feat-ctc-decode-pruning.md](2026-12-13-19-feat-ctc-decode-pruning.md) | CTCデコード高速化（等価性保証つき、公開API不変） | feat | なし | Low（効果検証後に判断） | 3 | - | DONE (レビュー待ち) |

## 完了・アーカイブ済み（`pbi/archive/`）

| 順序 | ID / ファイル | 概要 | 種別 | 依存 | RICE 優先度 | SP | PR | 状態 |
|---|---|---|---|---|---|---|---|---|
| 01 | [2026-12-12-01-feat-crate-skeleton-and-ci.md](archive/2026-12-12-01-feat-crate-skeleton-and-ci.md) | クレート骨組み・公開 API 型定義・feature 設計・CI 基盤 | feat | なし | High (基盤) | 3 | #1 | ARCHIVED |
| 02 | [2026-12-12-02-feat-int8-runtime-spike.md](archive/2026-12-12-02-feat-int8-runtime-spike.md) | Phase 0 スパイク: INT8 ONNX 演算子検査・`tract-onnx` 実行検証・Python パリティ比較 | feat (Spike) | 01 | Highest (ゲート) | 5 | #2 | ARCHIVED |
| 03 | [2026-12-12-03-feat-model-bundle-loader-sha256.md](archive/2026-12-12-03-feat-model-bundle-loader-sha256.md) | オフラインモデルローダ（`from_dir`/`from_bytes`）・SHA-256 検証・`vocab.json` パーサ | feat | 01 | High | 3 | #3 | ARCHIVED |
| 04 | [2026-12-12-04-feat-koume-line-detection-pipeline.md](archive/2026-12-12-04-feat-koume-line-detection-pipeline.md) | Koume 行検出前処理・後処理の純 Rust 実装（Letterbox/PSE/輪郭/回転 quad/書字方向） | feat | 01 | High | 8 | #4 | ARCHIVED |
| 05 | [2026-12-12-05-feat-kibinago-line-recognition-pipeline.md](archive/2026-12-12-05-feat-kibinago-line-recognition-pipeline.md) | Kibinago 縦横認識前処理・後処理の純 Rust 実装（射影変換/16px パディング/CTC+信頼度） | feat | 01, 03 | High | 5 | #5 | ARCHIVED |
| 06 | [2026-12-12-06-feat-runtime-backends-and-e2e-ocr.md](archive/2026-12-12-06-feat-runtime-backends-and-e2e-ocr.md) | 推論バックエンド本実装（`tract` / 任意 `ort`）と `OronoOcr` E2E 統合 | feat | 02, 03, 04, 05 | High | 8 | #6 | ARCHIVED |
| 07 | [2026-12-12-07-feat-optional-hf-model-download.md](archive/2026-12-12-07-feat-optional-hf-model-download.md) | 任意 `download` feature（純 Rust HTTP/TLS、HF 固定リビジョン取得＋SHA-256 検証） | feat | 03 | Medium | 5 | #8 | ARCHIVED |
| 08 | [2026-12-12-08-feat-ppocrv6-eval-harness.md](archive/2026-12-12-08-feat-ppocrv6-eval-harness.md) | 合成＋ローカル実スキャン評価ハーネスと PP-OCRv6 精度・速度・ルビ比較レポート | feat | 06 | High | 5 | #7 | ARCHIVED |
| 09 | [2026-12-12-09-feat-public-release-and-pdfukei-guide.md](archive/2026-12-12-09-feat-public-release-and-pdfukei-guide.md) | `github.com/armaniacs/orono-tiny-rs` 初回公開チェックリストと `pdfukei` アダプタ連携ガイド | feat | 06, 08 | Medium | 3 | #9 | ARCHIVED |
| 10 | [2026-12-12-10-fix-ort-assert-unwindsafe-comment.md](archive/2026-12-12-10-fix-ort-assert-unwindsafe-comment.md) | ort `catch_unwind(AssertUnwindSafe)` の rationale コメント追加 | fix | なし | Low | 1 | #11 | ARCHIVED |
| 11 | [2026-12-12-11-fix-download-fast-path-toc-tou-comment.md](archive/2026-12-12-11-fix-download-fast-path-toc-tou-comment.md) | download 高速パスの TOCTOU 時間窓をコメントで明記 | fix | なし | Low | 1 | #12 | ARCHIVED |
| 12 | [2026-12-12-12-fix-download-part-collision-resistance.md](archive/2026-12-12-12-fix-download-part-collision-resistance.md) | download `.part` 一時ファイル名の衝突耐性向上 | fix | なし | Low | 2 | #13 | ARCHIVED |
| 13 | [2026-12-12-13-fix-recognize-steps-min-comment.md](archive/2026-12-12-13-fix-recognize-steps-min-comment.md) | recognize `steps.min(*frames)` の意図をコメントで明記 | fix | なし | Low | 1 | #14 | ARCHIVED |
| 14 | [2026-12-12-14-fix-letterbox-oversize-comment.md](archive/2026-12-12-14-fix-letterbox-oversize-comment.md) | letterbox 入力 oversize 時の白パディング挙動をコメントで明記 | fix | なし | Low | 1 | #15 | ARCHIVED |
| 15 | [2026-12-12-15-fix-eval-bench-temporary-comment.md](archive/2026-12-12-15-fix-eval-bench-temporary-comment.md) | eval_bench `join_lines_for_eval` を評価ハーネス専用・暫定実装と明記 | fix | なし | Low | 1 | #16 | ARCHIVED |

## 完了時のアーカイブ運用

各 PBI が Definition of Done を満たして完了・レビュー済みになったら、完了済みファイルを `pbi/archive/` へ移動し、本台帳のアーカイブ一覧へ記録します。
