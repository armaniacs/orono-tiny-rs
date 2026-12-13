# PBI: 認識器の同時実行バッチ数を上限化（ピークメモリの予算制御）

## レビュー指摘

- `R-02`（code review 2026-12-13 / Critical #2）のうち**上限実装**部分: `batch_jobs.chunks(parallelism)` で最大 `parallelism` 件の packed 入力と logits を同時保持する（`src/recognize/mod.rs:123-151`）。
- 既定値（workers=4、`max_batch_size`=32、バケット 32 フレーム、`VOCAB_SIZE`=8708）で logits は `32 × 32 × 8708 × 4 B ≈ 34 MiB`／件。PBI-16 以前は 1 件ずつ直列だった。
- **PBI-21 の実測による補正（2026-12-13）**: logits は頁内の全バッチ分が復号前に保持され、同時実行数には依存しない。ピーク RSS を支配するのは `tract` の作業メモリで、32 フレームバッチでは入力＋logits の約 3.6〜6.4 倍を観測した（eval §10.4）。したがって予算は logits 単体ではなく「入力＋logits × 作業メモリ係数」で見積もる。
- 測定と推定式の文書化は PBI-21 で完了している前提。本 PBI は予算に基づく上限を実装する。

## ユーザーストーリー

ライブラリメンテナとして、長い行を多く含む頁でも認識器のピークメモリが `parallelism × max_batch_size` で無制限に膨らまないようにしたい、なぜならメモリは頁サイズと設定から予測できる必要があり、割当失敗はプロセス abort になるから

## ビジネス価値

- 同時に実行するバッチ（入力・logits・`tract` 作業メモリ）を予算内に抑え、大きな頁や `max_batch_size` を上げた利用者の事故を防ぐ
- 出力（テキスト・confidence）は一切変えない（不変条件: パディング幅は各行のバケットで決まり、同時実行数に依存しない。バッチ構成も変えない）
- 測定方法: 同時実行数を記録するテスト用バックエンドで上限以下を確認し、実装後のピーク RSS を PBI-21 の節へ追記する

## BDD受け入れシナリオ

```gherkin
Scenario: 同時実行の上限を導入しても認識結果が変わらない
  Given 同一バケットに入る 32 行の頁がある
  When  上限つきの同時実行数で認識する
  Then  全行のテキストと recognition_confidence が現行と完全一致する

Scenario: 上限を超える要求は分割されて同時常駐が抑えられる
  Given max_batch_size=32 で長行を多く含む頁がある
  When  認識する
  Then  同時に実行中のバッチ数が上限を超えて観測されない

Scenario: 同時実行数が 1 でも従来どおり動作する
  Given 並列度 1 のバックエンド
  When  認識する
  Then  出力は並列度 4 と完全一致する
```

## 受け入れ基準

- [x] 同時に保持する入出力＋作業メモリの上限を導入する（例: `inflight = min(parallelism, budget / (per_request_input_logits_bytes × working_set_multiplier))`。`budget` と係数は内部定数で `OronoConfig` を変えない）
- [x] `inflight_window` の境界値（1、上限ちょうど、上限超過、`batch=1`、並列度 1）を単体テストで固定する
- [x] 併走するバッチ数を記録できるテスト用バックエンドで「同時実行数 ≤ 上限」を検証する
- [x] 上限あり／なしで全行のテキスト・confidence が完全一致することを表明する
- [x] 実装後のピーク RSS を PBI-21 で追加した eval レポート節に「実装後」として追記する
- [x] 公開 API・`OronoConfig` の項目・既定値は変更しない（`max_batch_size` の上限検証は追加しない）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- `examples/eval_bench` で 32 行級の長行頁を処理し、`/usr/bin/time -l` のピーク RSS を実装前後で比較（速度は参考値、メモリが主対象）

### 統合テスト

- テスト用バックエンドに「同時実行中の呼び出し数」カウンタを持たせ、最大値が上限以下であることを検証
- 上限あり／なしで全文一致を検証

### 単体テスト

- `inflight_window(parallelism, per_request_bytes, budget)` の境界値（1、上限ちょうど、上限超過、`batch=1`）
- 戻り値が常に 1 以上であること

## 実装アプローチ

- **Outside-In**: 同時実行数を計測するテストを Red で書き、現行が上限を超えることを確認してから実装
- **Red-Green-Refactor**: 上限計算の純関数 → 呼び出し側の窓制御 → 計測・追記
- **リファクタリング**: `batch_jobs.chunks(parallelism)` を `batch_jobs.chunks(window)` に置き換えるだけに留め、`InferenceBackend` trait は変更しない

## 見積もり

2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: **PBI-21**（推定式と予算の根拠が先に必要）
- テスタビリティ: `run_recognizer_batches` はリクエスト配列を受け取るため、テスト用実装で「同時に走った件数」を `AtomicUsize` で観測できる
- 非機能要件: 上限を小さくしすぎると並列度が落ち速度が悪化する。速度とメモリのトレードオフを eval で確認
- 代替案: (a) 完了したリクエストからデコードする（trait 変更が必要）、(b) メモリ予算による窓制限（推奨・trait 不変）、(c) 常に直列（速度退行が大きい）

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# 同時保持している範囲を確認（requests 構築 → 一括実行 → outputs 保持）
sed -n '123,151p' src/recognize/mod.rs
# バックエンドの並列度と結果保持を確認
grep -n "fn run_recognizer_batches" -A 25 src/backend/tract.rs
# max_batch_size の検証（0 以外の上限が無い）
grep -n "max_batch_size" src/config.rs
# 語彙次元
grep -n "VOCAB_SIZE" src/backend/mod.rs
```

確認済み（2026-12-13）: `chunks(parallelism)` で `requests` を一括構築し、`outputs`（全リクエスト分の `Vec<f32>`）を受けてから復号している。`max_batch_size` は 1 以上のみ検証。`VOCAB_SIZE = 8708`。

### 実装手順

1. `RecordingBackend` に同時実行カウンタを追加し、「現行は 4 並列で 4 件常駐する」ことをテストで可視化する（Red）。
2. 推定バイト数と許容バッチを返す純関数を単体テスト付きで追加する。
3. `recognize_lines` の窓を `parallelism` から `inflight_window(...)` に置き換える。
4. 32行級の頁で実測し、PBI-21 の節へ「実装後」の値を追記する。

### 落とし穴

- 窓を実行時の空きメモリで動的に決めない（出力・速度が環境依存になり非決定的）。静的な推定値で決める。
- **窓の変更で `chunk_size`（バッチ構成）を変えない**こと。バッチ内の行数が変わると実モデルの数値（GEMM カーネル選択）が変わり得て「出力完全一致」の受け入れ基準を満たせなくなる。窓は「同時に何件走らせるか」だけに作用させる。
- `outputs.len() != jobs.len()` の検証は窓を変えても維持する。
- `max_batch_size` に新しい上限を設けると**公開設定の挙動変更**になるため、この PBI では実装しない（PBI-21 の文書化に留める）。
- 窓を小さくすると `map_ordered` のワーカー数も変わるため、`recognize_lines` 内の他の `parallelism` 用途（rectify・decode）と混同しない。
- 計測は `/usr/bin/time -l` の単発値ではなく、交互 A/B と複数回の中央値で行う（PBI-18 と同じ手法）。

## 実装結果（2026-12-13）

- 本番コード: `src/recognize/mod.rs`
- `RECOGNIZER_INFLIGHT_BUDGET_BYTES = 256 MiB`、`TRACT_WORKING_SET_MULTIPLIER = 6` を内部定数として追加。`estimated_request_bytes(batch, frames)` は packed 入力＋logits に係数を掛ける。係数は PBI-21 の実測 3.6〜6.4 倍の保守側。
- `inflight_window(parallelism, max_request_bytes, budget)` を追加し、`1..=parallelism` にクランプ。`batch_jobs` 全体の最大リクエストから 1 つの窓を決め、`chunks(inflight)` で実行する。バッチ構成・`chunk_size`・出力は変えない。
- `OronoConfig` と公開 API は不変。予算・係数は内部定数のみ。
- テスト:
  - `inflight_window_clamps_to_budget_and_parallelism`（境界値）
  - `estimated_request_bytes_counts_input_logits_and_working_set`（式の固定）
  - `production_budget_serializes_large_batches_but_keeps_small_ones_parallel`（32 行×32 フレーム→1、8 行×32 フレーム→4）
  - `inflight_budget_bounds_requests_without_changing_output`（予算 1 で 1 リクエストずつ、無制限とのテキスト・confidence ビット一致）
- 実測（eval §10.6、各 10 頁）: 127 行頁 p4 は 1,180,368,896 B → 592,297,984 B（約半減、p1 相当）。32 行頁は 451,149,824 B → 459,210,752 B（誤差範囲、窓は 4 のまま）。1 行頁は不変。
- 検証: `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` / `cargo check --no-default-features`。

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] 実装後のピークメモリ実測値が eval レポートに追記されている
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
