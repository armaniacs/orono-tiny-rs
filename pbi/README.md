# Product Backlog (`orono-tiny-rs`)

本ディレクトリは [設計書](../docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md) を縦切り（Vertical Slice）・BDD 受入シナリオ・Outside-In TDD 戦略つきで分解した PBI 台帳です。各 PBI は `pbi-create-bdd` 規約に従います。

## アクティブバックログ

完了済みの PBI は `pbi/archive/` にあります。v0.1.2 時点の全体コードレビュー指摘は以下の PBI にまとめています。2026-12-13 の v0.1.2→HEAD 差分レビュー指摘は PBI-45〜54、2026-12-14 のその配信分レビュー指摘は PBI-55〜59 として追加しています。2026-12-15 のチューニングラウンド（公開 API と純 Rust を維持したまま速度・メモリ・ロード時間・精度を改善）は PBI-63〜68 で（PBI-69 はその調査から生まれた後続バックログ）、計測記録は [docs/eval/2026-12-15-tuning-round.md](../docs/eval/2026-12-15-tuning-round.md) にあります。同日の第 2 チューニングラウンド（0.2.1 からさらに高速化する仮説の検証）から生まれた PBI は PBI-71〜80 で、仮説検証の記録は [docs/eval/2026-12-15-perf-round2-spike.md](../docs/eval/2026-12-15-perf-round2-spike.md) にあります。その実装（PBI-75 / 76 / 80 / 77）のコードレビュー指摘は PBI-81〜89 として追加しています。PBI-69・71〜86・88〜90 は実装済みのためアーカイブ済みです。2026-12-15 の大局的コードレビュー（`holistic-code-review`）の指摘は PBI-91〜96 として追加しています（PBI-95 は公開エラー型の判断待ちの backlog）。PBI-92・93・94・96 は実装・マージ済み、PBI-91 も実装済みのためアーカイブ済みです。2026-12-16 の大局的コード改善ラウンド（台帳: [2026-12-16-00-backlog-holistic-improvement.md](2026-12-16-00-backlog-holistic-improvement.md)）の PBI-97〜99 も実装・アーカイブ済みです。2026-12-17 の Rust エンジニアリング改善ラウンド（セキュリティ / 堅牢性 / 高速性 / 省資源、台帳: [2026-12-17-00-backlog-rust-engineering-improvement.md](2026-12-17-00-backlog-rust-engineering-improvement.md)）の PBI-100〜111 を追加し、PBI-100〜111 は実装・アーカイブ済みです。2026-12-23 の大局的コード改善ラウンド（台帳: [2026-12-23-00-backlog-holistic-improvement.md](2026-12-23-00-backlog-holistic-improvement.md)）の PBI-113〜130 も実装・アーカイブ済みです。表の順序は推奨する着手順です。

| 順序 | ファイル | 概要 | 種別 | 依存 | 優先度 | SP | 状態 |
|---|---|---|---|---|---|---|---|
| 87 | [2026-12-15-87-backlog-pages-default-concurrency.md](2026-12-15-87-backlog-pages-default-concurrency.md) | `PagesOptions` の既定 concurrency を小コア数ホストで再検討する | backlog | 80 | Low | 2 | 未着手（再開条件あり） |
| 112 | [2026-12-23-112-backlog-tract-upgrade-evaluation.md](2026-12-23-112-backlog-tract-upgrade-evaluation.md) | tract 0.23.12 以降へのアップグレード評価（認識速度・出力パリティ） | backlog | なし | Low | 3 | 調査済み・再開条件あり（0.23.13 待ち） |
| 62 | [2026-12-14-62-backlog-map-ordered-work-queue.md](2026-12-14-62-backlog-map-ordered-work-queue.md) | map_ordered の待ち合わせ解消 | backlog | なし | Low | 2 | 計測済み・改善なしのため未実装（再開条件あり） |
| 53 | [2026-12-13-53-backlog-relative-redirect-resolution.md](2026-12-13-53-backlog-relative-redirect-resolution.md) | redirect の相対 Location 解決 | backlog | 52 | Low | 3 | 未着手 |
| 95 | [2026-12-15-95-backlog-structured-error-context.md](2026-12-15-95-backlog-structured-error-context.md) | 公開エラー型で失敗種別と行文脈を構造化する | backlog | なし | Low | 5 | 未着手（再開条件あり） |
| 61 | [2026-12-14-61-backlog-negative-cache-plan-concretize-failure.md](2026-12-14-61-backlog-negative-cache-plan-concretize-failure.md) | plan concretize 失敗の再試行コスト抑制 | backlog | 45 | Low | 2 | 調査済み・前提不成立のため未実装（再開条件あり） |

### バックログ優先度（RICE 再採点、2026-12-17）

Reach は 1〜5 の相対指標、Impact は 3 / 2 / 1 / 0.5 / 0.25、Confidence は推定の確信度、Effort は SP。RICE スコア = (Reach × Impact × Confidence) / Effort。PBI-91〜111 はすべて完了・アーカイブ済み。2026-12-17 ラウンドの PBI は残っておらず、再開条件待ちの backlog（87・112・62・53・95・61）の推奨順位は下記のとおりです。

| 順位 | PBI | RICE | Reach | Impact | Confidence | Effort (SP) | 依存 | 根拠 |
|---|---:|---:|---:|---:|---:|---:|---|---|
| 1 | 87 | 0.50 | 2 | 1 | 50% | 2 | 80（完了） | 小コア数ホストでの過剰割り当て防止。4 コア以下での計測環境が必要 |
| 2 | 112 | 0.30 | 2 | 1 | 50% | 3 | なし | tract 0.23.12 の認識速度退行（約 23%）の解消待ち。固定解除の判断に実測が必要 |
| 3 | 62 | 0.20 | 1 | 0.5 | 80% | 2 | なし | 実パイプラインでは改善なしを計測済み。小粒度の map_ordered 多用ワークロードの観測が必要 |
| 4 | 53 | 0.17 | 1 | 1 | 50% | 3 | 52（完了） | download 利用者で CDN が相対 Location を返した場合の防御。実例が未観測 |
| 5 | 95 | 0.16 | 2 | 1 | 40% | 5 | なし | 公開エラー型の分類・文脈構造化。利用側の分類要件または 0.3.0 待ち |
| 6 | 61 | 0.13 | 1 | 0.5 | 50% | 2 | 45（完了） | 実モデル 1000 形状の探索で失敗は 0 件。失敗形状の観測が必要 |

## コードレビュー指摘のトレーサビリティ（2026-12-13）

`f7dab0c..HEAD`（PR #20〜#23）のコードレビューで挙げた指摘と対応 PBI の対応表です。全 13 件が PBI 化され、対応済みです。

| 指摘 ID | 内容 | 対応 PBI |
|---|---|---|
| R-01 | バケット化の実モデル等価性が手動 eval のみ（全行の入力形状が変わる） | 25 |
| R-02 | 並列化で `workers × max_batch_size` 分の logits が同時常駐しピークメモリが乗算（測定・文書化と上限実装で分割） | 21, 22 |
| R-03 | `append_padded_crop` のスライス添字が不変条件破壊でパニック（既存のパニック→`OronoError` 方針の外） | 20 |
| R-04 | 到達不能な「not contiguous」エラー分岐（tract は常に C-order ビュー） | 27 |
| R-05 | 設計書のグルーピング・デコード prefix・trait 表面が実装と乖離 | 28 |
| R-06 | `config.rs` の `max_batch_size` doc がバケット後の形状を説明していない | 28 |
| R-07 | CTC 等価テストの許容差 `1e-6` が f32 eps の約8倍で緩い | 23 |
| R-08 | tract テンソル変換テストが実質同経路比較で退行検出力が弱い | 24 |
| R-09 | 並列度・バッチ構成に対する出力不変性を固定するテストが無い | 26 |
| R-10 | 端数チャンク（1 行）がバケット幅へパディングされ計算量が増える | 29 |
| R-11 | letterbox 前処理で `thread::scope` を色ごとに生成（5 箇所で `default_worker_count()`） | 30 |
| R-12 | NaN 行の argmax が blank に落ちて文字が無言で欠落（テストで未固定） | 23 |
| R-13 | バケット化の評価が頁 CER のみで行単位一致の記録が無い | 25 |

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
| 16 | [2026-12-13-16-feat-line-level-parallelism.md](archive/2026-12-13-16-feat-line-level-parallelism.md) | 行単位並列化（認識＋検出前後処理、`std::thread::scope`、公開API不変） | feat | なし | High（最大の高速化余地） | 8 | #20 | ARCHIVED |
| 17 | [2026-12-13-17-feat-recognizer-frame-bucketing.md](archive/2026-12-13-17-feat-recognizer-frame-bucketing.md) | 認識器フレームバケット統合（推論呼び出し削減、公開API不変） | feat | なし | Medium | 3 | #21 | ARCHIVED |
| 18 | [2026-12-13-18-feat-eliminate-hot-loop-copies.md](archive/2026-12-13-18-feat-eliminate-hot-loop-copies.md) | ホットループのコピー排除（ピークメモリ削減、公開API不変） | feat | なし | Medium（hygiene） | 3 | #22 | ARCHIVED |
| 19 | [2026-12-13-19-feat-ctc-decode-pruning.md](archive/2026-12-13-19-feat-ctc-decode-pruning.md) | CTCデコード高速化（等価性保証つき、公開API不変） | feat | なし | Low（効果検証後に判断） | 3 | #23 | ARCHIVED |
| 20 | [2026-12-13-20-fix-panic-free-batch-packing.md](archive/2026-12-13-20-fix-panic-free-batch-packing.md) | バッチ詰め直しのパニックフリー化（不変条件破壊を `OronoError` で返す） | fix | なし | Medium | 1 | #25 | ARCHIVED |
| 21 | [2026-12-13-21-fix-measure-and-document-inflight-memory.md](archive/2026-12-13-21-fix-measure-and-document-inflight-memory.md) | 認識器ピークメモリの実測と推定式の文書化（コード変更なし） | fix | なし | High | 1 | #24 | ARCHIVED |
| 22 | [2026-12-13-22-fix-bound-recognizer-inflight-memory.md](archive/2026-12-13-22-fix-bound-recognizer-inflight-memory.md) | 認識器の同時実行バッチ数を上限化（ピークメモリの予算制御） | fix | 21 | High | 2 | #26 | ARCHIVED |
| 23 | [2026-12-13-23-fix-ctc-equivalence-test-rigor.md](archive/2026-12-13-23-fix-ctc-equivalence-test-rigor.md) | CTC 等価テストの裏付け強化（許容差の根拠と NaN 行の固定） | fix | なし | Medium | 2 | #24 | ARCHIVED |
| 24 | [2026-12-13-24-fix-tract-tensor-conversion-test.md](archive/2026-12-13-24-fix-tract-tensor-conversion-test.md) | tract テンソル変換テストの実効性向上（異常系と前提の明示） | fix | なし | Medium | 1 | #24 | ARCHIVED |
| 25 | [2026-12-13-25-feat-real-model-bucket-parity.md](archive/2026-12-13-25-feat-real-model-bucket-parity.md) | バケット化の実モデル等価性テスト（バケット有無の行単位比較） | feat | なし | High | 5 | #24 | ARCHIVED |
| 26 | [2026-12-13-26-feat-parallelism-invariance-test.md](archive/2026-12-13-26-feat-parallelism-invariance-test.md) | 並列度・バッチ構成に対する認識結果の不変性テスト | feat | なし | Medium | 2 | #28 | ARCHIVED |
| 27 | [2026-12-13-27-fix-remove-unreachable-contiguity-branches.md](archive/2026-12-13-27-fix-remove-unreachable-contiguity-branches.md) | 到達不能な「not contiguous」エラー分岐の削除 | fix | なし | Low | 1 | #29 | ARCHIVED |
| 28 | [2026-12-13-28-fix-sync-design-doc-and-config.md](archive/2026-12-13-28-fix-sync-design-doc-and-config.md) | 設計書・`max_batch_size` 説明と実装の整合 | fix | 21, 22 | Medium | 2 | #27 | ARCHIVED |
| 29 | [2026-12-13-29-backlog-reduce-wasted-bucket-padding.md](archive/2026-12-13-29-backlog-reduce-wasted-bucket-padding.md) | 分割チャンクでの無駄なバケットパディング削減 | backlog | 25 | Low | 2 | #30 | ARCHIVED |
| 30 | [2026-12-13-30-backlog-letterbox-thread-spawn-overhead.md](archive/2026-12-13-30-backlog-letterbox-thread-spawn-overhead.md) | letterbox 前処理のスレッド生成回数削減 | backlog | なし | Low | 2 | #24 | ARCHIVED |
| 31 | [2026-12-13-31-fix-nonfinite-logits-policy.md](archive/2026-12-13-31-fix-nonfinite-logits-policy.md) | 非有限 logits（NaN/Infinity）の方針決定と文字欠落の解消 | fix | 23 | Medium | 2 | #33 | ARCHIVED |
| 32 | [2026-12-13-32-fix-bound-detect-input-size.md](archive/2026-12-13-32-fix-bound-detect-input-size.md) | 検出入力サイズの上限化（allocation abort 防止） | fix | なし | High | 3 | #41 | ARCHIVED |
| 33 | [2026-12-13-33-fix-bound-recognize-detected-input.md](archive/2026-12-13-33-fix-bound-recognize-detected-input.md) | recognize_detected の行数・crop・logits 予算 | fix | 22 | High | 5 | #42 | ARCHIVED |
| 34 | [2026-12-13-34-fix-loader-bounded-read.md](archive/2026-12-13-34-fix-loader-bounded-read.md) | from_dir の読み込み上限・通常ファイル検証 | fix | なし | High | 3 | #43 | ARCHIVED |
| 35 | [2026-12-13-35-fix-download-hardening.md](archive/2026-12-13-35-fix-download-hardening.md) | download の本文上限・redirect・パス・rename | fix | なし | High | 5 | #37 | ARCHIVED |
| 36 | [2026-12-13-36-fix-recognizer-output-contract.md](archive/2026-12-13-36-fix-recognizer-output-contract.md) | 認識器出力契約の厳格化 | fix | なし | Medium | 3 | #47 | ARCHIVED |
| 37 | [2026-12-13-37-fix-degenerate-quad-and-error-context.md](archive/2026-12-13-37-fix-degenerate-quad-and-error-context.md) | 退化 quad 拒否・非有限 logits の行特定 | fix | 31 | Medium | 3 | #48 | ARCHIVED |
| 38 | [2026-12-13-38-fix-public-api-evolvability.md](archive/2026-12-13-38-fix-public-api-evolvability.md) | 0.2.0 破壊的変更: non_exhaustive・builder・Io 文脈・Debug・intra_threads・docs 同期・移行ガイド | fix | なし | Medium | 5 | #40 | ARCHIVED |
| 39 | [2026-12-13-39-fix-ort-environment-lifecycle.md](archive/2026-12-13-39-fix-ort-environment-lifecycle.md) | ort 環境初期化の process 単位化 | fix | なし | Medium | 3 | #38 | ARCHIVED |
| 40 | [2026-12-13-40-fix-backend-panic-and-validator-unification.md](archive/2026-12-13-40-fix-backend-panic-and-validator-unification.md) | panic 変換・検証一本化・長さ検証 | fix | 36 | Medium | 5 | #46 | ARCHIVED |
| 41 | [2026-12-13-41-fix-letterbox-threads-and-valid-rect.md](archive/2026-12-13-41-fix-letterbox-threads-and-valid-rect.md) | letterbox のスレッド数・valid 矩形・丸め | fix | 40 | Low | 5 | #39 | ARCHIVED |
| 42 | [2026-12-13-42-feat-plan-cache-realistic-coverage.md](archive/2026-12-13-42-feat-plan-cache-realistic-coverage.md) | plan cache の実頁カバレッジ・warmup 整合 | feat | 29 | Low | 5 | #49 | ARCHIVED |
| 43 | [2026-12-13-43-backlog-loader-verify-off-and-double-read.md](archive/2026-12-13-43-backlog-loader-verify-off-and-double-read.md) | verify off 時の検査・二重読み込み削減 | backlog | 34, 38 | Low | 5 | #44 | ARCHIVED |
| 44 | [2026-12-13-44-feat-text-invariance-under-batching.md](archive/2026-12-13-44-feat-text-invariance-under-batching.md) | バッチ構成に対するテキスト不変性の実測 | feat | 25, 26, 29 | Low | 3 | #45, #73 | ARCHIVED |
| 45 | [2026-12-13-45-fix-plan-cache-memory-and-eviction.md](archive/2026-12-13-45-fix-plan-cache-memory-and-eviction.md) | plan cache のメモリ実測と eviction 方針の再検討 | fix | 42 | Medium | 5 | #52 | ARCHIVED |
| 46 | [2026-12-13-46-fix-bound-recognize-detected-image.md](archive/2026-12-13-46-fix-bound-recognize-detected-image.md) | recognize_detected の画像サイズ上限 | fix | 32 | Medium | 2 | #53 | ARCHIVED |
| 47 | [2026-12-13-47-fix-recognizer-frame-length-overflow.md](archive/2026-12-13-47-fix-recognizer-frame-length-overflow.md) | 認識器入力長検証の checked 演算 | fix | 40 | Low | 1 | #54 | ARCHIVED |
| 48 | [2026-12-13-48-fix-projective-map-nonfinite.md](archive/2026-12-13-48-fix-projective-map-nonfinite.md) | 射影変換の逆行列の非有限ガード | fix | 37 | Low | 1 | #55 | ARCHIVED |
| 49 | [2026-12-13-49-fix-recognizer-output-length-overflow.md](archive/2026-12-13-49-fix-recognizer-output-length-overflow.md) | recognizer 出力長検証の checked 演算 | fix | 40 | Low | 1 | #56 | ARCHIVED |
| 50 | [2026-12-13-50-fix-row-chunk-contract.md](archive/2026-12-13-50-fix-row-chunk-contract.md) | for_each_row_chunk_mut の半端行契約 | fix | 41 | Low | 1 | #57 | ARCHIVED |
| 51 | [2026-12-13-51-fix-steps-error-line-context.md](archive/2026-12-13-51-fix-steps-error-line-context.md) | steps エラーへの行文脈付与 | fix | 37 | Low | 1 | #58 | ARCHIVED |
| 52 | [2026-12-13-52-fix-download-redirect-host-policy.md](archive/2026-12-13-52-fix-download-redirect-host-policy.md) | download redirect の許可ホスト最小化 | fix | 35 | Low | 2 | #59 | ARCHIVED |
| 54 | [2026-12-13-54-fix-readme-version-sync.md](archive/2026-12-13-54-fix-readme-version-sync.md) | README のバージョン表記同期 | fix | 38 | Low | 1 | #60 | ARCHIVED |
| 55 | [2026-12-14-55-fix-recognize-detected-error-order-doc.md](archive/2026-12-14-55-fix-recognize-detected-error-order-doc.md) | recognize_detected rustdoc のエラー順序修正 | fix | 37, 33 | Medium | 1 | #63, #69 | ARCHIVED |
| 56 | [2026-12-14-56-fix-homography-inverse-components-finite.md](archive/2026-12-14-56-fix-homography-inverse-components-finite.md) | invert_homography の全成分有限性 | fix | 48 | Medium | 1 | #64, #69 | ARCHIVED |
| 57 | [2026-12-14-57-fix-redirect-policy-strictness.md](archive/2026-12-14-57-fix-redirect-policy-strictness.md) | redirect ポリシーの定数・scheme 整理 | fix | 52 | Low | 1 | #65, #69 | ARCHIVED |
| 58 | [2026-12-14-58-fix-plan-cache-test-comment.md](archive/2026-12-14-58-fix-plan-cache-test-comment.md) | plan cache 容量テストのコメント更新 | fix | 42, 45 | Low | 1 | #66, #69 | ARCHIVED |
| 59 | [2026-12-14-59-fix-bounded-cache-insert-contract.md](archive/2026-12-14-59-fix-bounded-cache-insert-contract.md) | BoundedCache::insert 契約の明示 | fix | 45 | Low | 1 | #67, #69 | ARCHIVED |
| 60 | [2026-12-14-60-backlog-investigate-huge-homography-inverse.md](archive/2026-12-14-60-backlog-investigate-huge-homography-inverse.md) | 極端に大きい逆ホモグラフィ成分の下流影響調査 | backlog | 56 | Low | 1 | #76 | ARCHIVED |
| 63 | [2026-12-15-63-feat-tuning-benchmark-harness.md](archive/2026-12-15-63-feat-tuning-benchmark-harness.md) | チューニング前後の interleaved A/B 計測基盤 | feat | なし | High (基盤) | 3 | #79 | ARCHIVED |
| 64 | [2026-12-15-64-feat-detector-inference-tuning.md](archive/2026-12-15-64-feat-detector-inference-tuning.md) | tract 検出器の推論高速化（専用スレッドプールと ReduceMax 書き換え） | feat | 63 | High | 3 | #80 | ARCHIVED |
| 65 | [2026-12-15-65-feat-lazy-recognizer-fallback-plan.md](archive/2026-12-15-65-feat-lazy-recognizer-fallback-plan.md) | 認識器の単一パースと fallback plan の遅延構築 | feat | 63 | High | 3 | #81 | ARCHIVED |
| 66 | [2026-12-15-66-feat-recognizer-plan-cache-option.md](archive/2026-12-15-66-feat-recognizer-plan-cache-option.md) | ピークメモリの主因（認識器 plan cache）の特定と、メモリ優先の設定 `plan_cache_capacity` の追加 | feat | 63, 65 | Medium | 5 | #82 | ARCHIVED |
| 67 | [2026-12-15-67-feat-parallel-plan-build-and-detect-postprocess.md](archive/2026-12-15-67-feat-parallel-plan-build-and-detect-postprocess.md) | 未構築の固定形状 plan の並列構築（検出後処理の直列化は効果が計れず見送り） | feat | 63, 65 | Medium | 3 | #83 | ARCHIVED |
| 68 | [2026-12-15-68-backlog-accuracy-spike.md](archive/2026-12-15-68-backlog-accuracy-spike.md) | 精度改善の調査（ルビの内訳特定、閾値スイープは不採用） | backlog | 63 | Medium | 3 | #84 | ARCHIVED |
| 70 | [2026-12-15-70-feat-memory-first-default.md](archive/2026-12-15-70-feat-memory-first-default.md) | 認識器の既定をメモリ優先（plan cache 容量 0）にする | feat | 66 | High | 2 | #86 | ARCHIVED |
| 71 | [2026-12-15-71-feat-op-profiler-harness.md](archive/2026-12-15-71-feat-op-profiler-harness.md) | tract の演算別プロファイラを ignored テストとして残す | feat | なし | High (基盤) | 2 | #90 | ARCHIVED |
| 72 | [2026-12-15-72-feat-detector-dyrelu-matmul-split.md](archive/2026-12-15-72-feat-detector-dyrelu-matmul-split.md) | 検出器の DyReLU 型活性化の行列積分割（検出 -27%、ビット一致） | feat | 71 | High | 3 | #90 | ARCHIVED |
| 73 | [2026-12-15-73-feat-symbolic-recognizer-relu-unary.md](archive/2026-12-15-73-feat-symbolic-recognizer-relu-unary.md) | 認識器の Relu を単項演算化しシンボリック plan を高速化（認識 -21%、ビット一致） | feat | 71 | High | 3 | #90 | ARCHIVED |
| 74 | [2026-12-15-74-feat-parallel-model-load.md](archive/2026-12-15-74-feat-parallel-model-load.md) | 3 モデルの並列ロードとシンボリック plan の事前構築（ロード -28%） | feat | なし | Medium | 2 | #90 | ARCHIVED |
| 75 | [2026-12-15-75-feat-detector-threads-config.md](archive/2026-12-15-75-feat-detector-threads-config.md) | 検出器のスレッド数を設定できるようにする（追加 API） | feat | なし | Medium | 2 | #90 | ARCHIVED |
| 76 | [2026-12-15-76-feat-shared-engine-sync.md](archive/2026-12-15-76-feat-shared-engine-sync.md) | 1 つのエンジンを複数スレッドで共有できるようにする（第 1 層、追加 API、同時処理で +50% 以上の見込み。ort は対象外） | feat | 72, 73, 74 | High | 5 | #90 | ARCHIVED |
| 80 | [2026-12-15-80-feat-recognize-pages-api.md](archive/2026-12-15-80-feat-recognize-pages-api.md) | 複数ページを同時に処理する便利 API（第 2 層、コールバック形式。ort は対象外） | feat | 76, 75 | Medium | 3 | #90 | ARCHIVED |
| 81 | [2026-12-15-81-fix-pages-break-race.md](archive/2026-12-15-81-fix-pages-break-race.md) | `recognize_pages_with` の `Break` 後に新しいページが開始される競合を修正する | fix | 80 | High | 2 | #90 | ARCHIVED |
| 82 | [2026-12-15-82-fix-recognizer-lock-scope.md](archive/2026-12-15-82-fix-recognizer-lock-scope.md) | plan cache 有効時の `run_recognizer` で推論中もロックを保持する | fix | 76 | High | 2 | #90 | ARCHIVED |
| 83 | [2026-12-15-83-fix-pages-concurrency-bound.md](archive/2026-12-15-83-fix-pages-concurrency-bound.md) | `PagesOptions::concurrency` の過大値でスレッド生成 panic しないようにする | fix | 80 | Medium | 1 | #90 | ARCHIVED |
| 84 | [2026-12-15-84-fix-pages-iterator-panic.md](archive/2026-12-15-84-fix-pages-iterator-panic.md) | `recognize_pages_with` でページ供給イテレータの panic を `OronoError` に変換する | fix | 80, 81 | Medium | 2 | #90 | ARCHIVED |
| 85 | [2026-12-15-85-fix-ort-test-unused-mut.md](archive/2026-12-15-85-fix-ort-test-unused-mut.md) | `ort` feature のテストで出る `unused mut` 警告を解消する | fix | 76 | Low | 1 | #90 | ARCHIVED |
| 86 | [2026-12-15-86-docs-pages-rustdoc-and-panic-test.md](archive/2026-12-15-86-docs-pages-rustdoc-and-panic-test.md) | `recognize_pages` 系の rustdoc を明確にし、ページ処理 panic のテストを追加する | docs | 80 | Low | 1 | #90 | ARCHIVED |
| 88 | [2026-12-15-88-fix-e2e-test-diagnostics.md](archive/2026-12-15-88-fix-e2e-test-diagnostics.md) | 実モデル e2e テストの不一致メッセージと固定ページ数チェックを直す | fix | 76, 80 | Low | 1 | #90 | ARCHIVED |
| 69 | [2026-12-15-69-backlog-optional-ruby-filter.md](archive/2026-12-15-69-backlog-optional-ruby-filter.md) | ルビ行を任意で除外する後処理（既定は無効） | backlog | 68 | Low | 5 | #90 | ARCHIVED |
| 77 | [2026-12-15-77-docs-build-profile-guidance.md](archive/2026-12-15-77-docs-build-profile-guidance.md) | README に推奨ビルド設定（LTO、dev での依存最適化）を書く | docs | なし | Medium | 1 | #90 | ARCHIVED |
| 89 | [2026-12-15-89-fix-readme-relative-link.md](archive/2026-12-15-89-fix-readme-relative-link.md) | README の計測記録への相対リンクを絶対 URL に揃える | fix | 77 | Low | 1 | #90 | ARCHIVED |
| 79 | [2026-12-15-79-backlog-remaining-op-hotspots.md](archive/2026-12-15-79-backlog-remaining-op-hotspots.md) | 第 2 ラウンドで残った演算のホットスポットの調査 | backlog | 71, 72, 73 | Low | 2 | #94 | ARCHIVED |
| 90 | [2026-12-15-90-feat-detector-reduce-max-axis2.md](archive/2026-12-15-90-feat-detector-reduce-max-axis2.md) | 検出器の軸 2 方向 `Reduce<Max>` を専用演算で速くする | feat | 79 | High | 1 | #94 | ARCHIVED |
| 78 | [2026-12-15-78-backlog-optional-exact-frame-width.md](archive/2026-12-15-78-backlog-optional-exact-frame-width.md) | 認識器の入力を行本来の幅で推論する任意設定 `exact_frame_width`（既定は 8 フレームのまま） | feat | なし | Low (0.67) | 3 | #95 | ARCHIVED |
| 92 | [2026-12-15-92-fix-recognizer-batch-planner-separation.md](archive/2026-12-15-92-fix-recognizer-batch-planner-separation.md) | 認識バッチ計画を純関数へ切り出し、ルビ除外の適用を共有する | fix | なし | Low | 5 | #101 | ARCHIVED |
| 93 | [2026-12-15-93-fix-pages-concurrency-runtime-capability.md](archive/2026-12-15-93-fix-pages-concurrency-runtime-capability.md) | ページ並列化の可否をビルド feature ではなく実行時バックエンド能力で判定する | fix | なし | High | 2 | #100 | ARCHIVED |
| 94 | [2026-12-15-94-fix-from-pretrained-error-classification.md](archive/2026-12-15-94-fix-from-pretrained-error-classification.md) | `from_pretrained` のフォールバックを再取得で直る失敗だけに限定し、元のエラーを保持する | fix | なし | Medium | 2 | #99 | ARCHIVED |
| 91 | [2026-12-15-91-fix-backend-contract-single-source.md](archive/2026-12-15-91-fix-backend-contract-single-source.md) | tract/ort 間で重複するモデル入出力契約を 1 箇所に集約する | fix | なし | Medium | 3 | #104 | ARCHIVED |
| 96 | [2026-12-15-96-fix-worker-panic-conversion-consolidation.md](archive/2026-12-15-96-fix-worker-panic-conversion-consolidation.md) | 並列 worker の panic→エラー変換を共通ヘルパへ集約する | fix | なし | High | 1 | #103 | ARCHIVED |
| 97 | [2026-12-16-97-fix-page-image-conversion-single-pass.md](archive/2026-12-16-97-fix-page-image-conversion-single-pass.md) | ページ画像の RGB 変換を検出・認識で共有し、1 回の変換で通す | fix | なし | Medium | 3 | #110 | ARCHIVED |
| 98 | [2026-12-16-98-fix-runtime-capability-single-source.md](archive/2026-12-16-98-fix-runtime-capability-single-source.md) | ランタイムのコンパイル可否とオプション対応を `RuntimeKind::capabilities()` に集約する | fix | 97 | Medium | 2 | #110 | ARCHIVED |
| 99 | [2026-12-16-99-fix-plan-cache-prebuild-remaining-capacity.md](archive/2026-12-16-99-fix-plan-cache-prebuild-remaining-capacity.md) | tract の plan 事前構築をキャッシュの残り容量の範囲に収める | fix | なし | High | 1 | #110 | ARCHIVED |
| 100 | [2026-12-17-100-fix-rgb-direct-rectification.md](archive/2026-12-17-100-fix-rgb-direct-rectification.md) | RGB ページから行 crop を直接サンプリングし、全ページのグレースケール変換を廃止する | fix | なし | High | 3 | #116 | ARCHIVED |
| 101 | [2026-12-17-101-fix-loader-warmup-panic-guards.md](archive/2026-12-17-101-fix-loader-warmup-panic-guards.md) | モデル読み込みと warmup の panic を全経路で `OronoError` に変換する | fix | なし | High | 1 | #115 | ARCHIVED |
| 102 | [2026-12-17-102-fix-from-bytes-size-limits.md](archive/2026-12-17-102-fix-from-bytes-size-limits.md) | `from_bytes` にも資産ごとのサイズ上限を適用する | fix | なし | High | 1 | #114 | ARCHIVED |
| 103 | [2026-12-17-103-fix-logits-zero-copy.md](archive/2026-12-17-103-fix-logits-zero-copy.md) | 推論ロジットの `to_vec` コピーを廃止して所有権を移譲する | fix | なし | High | 3 | #119 | ARCHIVED |
| 104 | [2026-12-17-104-fix-download-cache-hardening.md](archive/2026-12-17-104-fix-download-cache-hardening.md) | download の一時ファイル作成とキャッシュディレクトリを安全化する | fix | なし | High | 2 | #122 | ARCHIVED |
| 105 | [2026-12-17-105-fix-letterbox-streaming-resize.md](archive/2026-12-17-105-fix-letterbox-streaming-resize.md) | letterbox の面積平均リサイズを行ストリーミング化して一時バッファを削減する | fix | なし | Medium | 3 | #118 | ARCHIVED |
| 106 | [2026-12-17-106-fix-batch-plan-linear-grouping.md](archive/2026-12-17-106-fix-batch-plan-linear-grouping.md) | `plan_batches` のグルーピングを線形時間にし、形状ごとの初出順を保つ | fix | なし | Medium | 1 | #121 | ARCHIVED |
| 107 | [2026-12-17-107-fix-page-prep-single-source.md](archive/2026-12-17-107-fix-page-prep-single-source.md) | `RgbPage` を中立モジュールへ移し、検証済みページ生成を単一化する | fix | なし | Medium | 2 | #124 | ARCHIVED |
| 108 | [2026-12-17-108-fix-line-input-validation.md](archive/2026-12-17-108-fix-line-input-validation.md) | `recognize_detected` の行入力検証を強化し、未検査演算と過大 polygon を防ぐ | fix | なし | Medium | 2 | #125 | ARCHIVED |
| 109 | [2026-12-17-109-fix-recognize-preprocess-consolidation.md](archive/2026-12-17-109-fix-recognize-preprocess-consolidation.md) | 認識前処理・語彙エラー処理を私有コアへ集約する（順序契約維持） | fix | なし | Medium | 2 | #126 | ARCHIVED |
| 110 | [2026-12-17-110-backlog-cross-page-memory-budget.md](archive/2026-12-17-110-backlog-cross-page-memory-budget.md) | エンジン横断のページメモリ予算で複数ページ同時処理のピークメモリを上限化する | backlog | 100, 103, 105 | Medium | 5 | — | ARCHIVED |
| 111 | [2026-12-17-111-backlog-review-structural-debts.md](archive/2026-12-17-111-backlog-review-structural-debts.md) | レビュー残務の内部構造整理（到達不能 cfg 分岐・単一情報源・事前構築テスト） | backlog | なし | Low (0.35) | 2 | — | ARCHIVED |
| 113 | [2026-12-23-113-fix-page-worker-drop-image-before-wait.md](archive/2026-12-23-113-fix-page-worker-drop-image-before-wait.md) | ページワーカーが待機前にページ画像を解放する | fix | なし | Low | 1 | 本ラウンド | ARCHIVED |
| 114 | [2026-12-23-114-fix-letterbox-horizontal-cache-taps.md](archive/2026-12-23-114-fix-letterbox-horizontal-cache-taps.md) | letterbox の水平行キャッシュを実際の縦タップ数に追従させる | fix | なし | Low | 2 | 本ラウンド | ARCHIVED |
| 115 | [2026-12-23-115-fix-detector-buffer-lifetime.md](archive/2026-12-23-115-fix-detector-buffer-lifetime.md) | 検出器バッファの早期解放と PSE 確率配列の廃止 | fix | なし | Low | 2 | 本ラウンド | ARCHIVED |
| 116 | [2026-12-23-116-refactor-map-ordered-thread-spawn.md](archive/2026-12-23-116-refactor-map-ordered-thread-spawn.md) | map_ordered のスレッド生成を 1 スコープにまとめる | refactor | なし | Low | 3 | 本ラウンド | ARCHIVED |
| 117 | [2026-12-23-117-fix-backend-contract-consistency.md](archive/2026-12-23-117-fix-backend-contract-consistency.md) | tract/ort の入力形状とエラー文言を共有する | fix | なし | Low | 2 | 本ラウンド | ARCHIVED |
| 118 | [2026-12-23-118-refactor-backend-options.md](archive/2026-12-23-118-refactor-backend-options.md) | create_backend の位置引数を BackendOptions にまとめる | refactor | なし | Low | 2 | 本ラウンド | ARCHIVED |
| 119 | [2026-12-23-119-refactor-backend-trait-adapter.md](archive/2026-12-23-119-refactor-backend-trait-adapter.md) | 排他バックエンドのアダプタを generics に統合する | refactor | なし | Low | 5 | 本ラウンド | ARCHIVED |
| 120 | [2026-12-23-120-refactor-tract-module-split.md](archive/2026-12-23-120-refactor-tract-module-split.md) | backend/tract.rs を cache / load / rewrite / tests に分割する | refactor | なし | Low | 5 | 本ラウンド | ARCHIVED |
| 121 | [2026-12-23-121-fix-page-preparation-cow-validation.md](archive/2026-12-23-121-fix-page-preparation-cow-validation.md) | ページ準備の RGB コピーをなくし寸法検証を単一境界に集約する | fix | なし | Low | 5 | 本ラウンド | ARCHIVED |
| 122 | [2026-12-23-122-fix-recognize-crop-lifetime-memory-model.md](archive/2026-12-23-122-fix-recognize-crop-lifetime-memory-model.md) | 認識パイプラインの crop 早期解放と MemoryModel 集約 | fix | なし | Low | 5 | 本ラウンド | ARCHIVED |
| 123 | [2026-12-23-123-refactor-line-geometry-single-computation.md](archive/2026-12-23-123-refactor-line-geometry-single-computation.md) | 行ジオメトリを 1 回計算し検証と warp で共有する | refactor | なし | Low | 5 | 本ラウンド | ARCHIVED |
| 124 | [2026-12-23-124-refactor-recognize-module-split.md](archive/2026-12-23-124-refactor-recognize-module-split.md) | recognize/mod.rs を budget / plan / tests に分割する | refactor | なし | Low | 5 | 本ラウンド | ARCHIVED |
| 127 | [2026-12-23-127-fix-download-limits-classification-trust-cache.md](archive/2026-12-23-127-fix-download-limits-classification-trust-cache.md) | download/loader の上限・分類・URL 検証・キャッシュ管理を整理する | fix | なし | Low | 13 | 本ラウンド | ARCHIVED |
| 128 | [2026-12-23-128-fix-page-source-stop-flag.md](archive/2026-12-23-128-fix-page-source-stop-flag.md) | PageSource の停止フラグを分離する | fix | なし | Low | 3 | 本ラウンド | ARCHIVED |
| 129 | [2026-12-23-129-refactor-lib-download-responsibilities.md](archive/2026-12-23-129-refactor-lib-download-responsibilities.md) | download 用の回復判定を download モジュールへ戻す | refactor | なし | Low | 2 | 本ラウンド | ARCHIVED |
| 130 | [2026-12-23-130-refactor-test-fixtures.md](archive/2026-12-23-130-refactor-test-fixtures.md) | テスト fixture（語彙・疑似乱数）を共通化する | refactor | なし | Low | 2 | 本ラウンド | ARCHIVED |

## 完了時のアーカイブ運用

各 PBI が Definition of Done を満たして完了・レビュー済みになったら、完了済みファイルを `pbi/archive/` へ移動し、本台帳のアーカイブ一覧へ記録します。
