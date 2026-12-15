# PBI: 1 つのエンジンを複数スレッドで共有できるようにする（第 1 層）

## ユーザーストーリー
複数ページをまとめて OCR するライブラリ利用者として、1 つの `OronoOcr` を rayon やスレッドプールから共有して、ページを同時に処理したい。いまは公開メソッドがすべて `&mut self` で、1 ページずつしか処理できず、並列にするにはモデルごと複製するしかない。

## ビジネス価値
- 使い捨ての試作（モデルを複製した複数エンジン）では、synthetic 10 ページで 2.97 → 4.52 pages/s（2 並列、+52%）、drill 16 ページで 1.23 → 2.02 pages/s（+64%）。テキストは全ケースで一致した（2026-12-15 実測）。
- 検出と認識を重ねる元案（旧 PBI-76）は +12〜28% で、上限も低い。同時処理のほうが効く。
- 土台を `Sync` にすると、利用者は rayon、tokio の `spawn_blocking`、自前のスレッドプールのどれでも使える。

## 前提と範囲
- 対象は既定ビルド（tract）のみ。`ort` feature は実装も並列実行も行わない（ort は純 Rust ではなく、`Session::run` の並行実行は未検証）。`ort` ビルドでは `Sync` を満たさなくてよい。満たせない場合は feature ごとに型の境界を分け、既定ビルドの公開 API を変えない。
- 認識器の plan cache が有効（`plan_cache_capacity` が `Some(n)`、n > 0）の場合は、従来どおり排他（内部 `Mutex` で直列化）とする。並列対象は既定の容量 0（シンボリック plan のみ）。

## BDD受け入れシナリオ

```gherkin
Scenario: 共有したエンジンで複数ページを同時に処理できる
  Given 既定設定の OronoOcr を Arc で共有している
  When 複数スレッドが同時に &self の API で別々のページを処理する
  Then 各ページの結果は、同じページを 1 スレッドで処理した結果とテキスト・行数が一致する

Scenario: 既存の呼び出しは変わらない
  Given 0.2.1 と同じ使い方（&mut self の recognize など）
  When 既存のコードをビルドして実行する
  Then コンパイルが通り、結果は変わらない

Scenario: plan cache を有効にした場合
  Given plan_cache_capacity が Some(4)
  When 複数スレッドが同時に処理する
  Then 結果は正しく、認識器の呼び出しは直列化される

Scenario: ワーカーの panic
  Given 処理中のスレッドが panic する
  Then 他のスレッドの処理は影響を受けず、エンジンは以後も使える
```

## 受け入れ基準
- [x] `OronoOcr` が既定ビルドで `Send + Sync` になる（コンパイル時アサーションで固定する）
- [x] 同時に呼べる `&self` の API を追加する。案: `recognize_shared(&self, &DynamicImage)` と `detect_shared`。名前と、既存 `&mut self` メソッドをこれらの薄いラッパにするかは設計で決めて doc に書く
- [x] `InferenceBackend` の内部を分け、検出器（不変の `Arc` plan）と認識器（容量 0 は不変、`Some(n)` は `Mutex`）を `&self` で呼べるようにする。既存の公開 API とシグネチャは変えない
- [x] 既定では内部スレッドの合計が過剰にならないようにする（検出器プール最大 4、認識ワーカー最大 4）。同時処理時の方針は PBI-75 と合わせて決め、doc に書く
- [x] 1 つのモデルを共有した構成で、同時 1 / 2 / 3 / 4 のスループットとピーク RSS を記録する（複製エンジン構成との比較を含む）
- [x] 4 データセット全ページで、同時処理のテキストと縦横別の行数が直列と一致する
- [x] `cargo test` / `clippy -D warnings` / `fmt` / `check --no-default-features` が通る

## テスト戦略（t_wadaスタイル）

### 単体（CI）
- `Send + Sync` のコンパイル時アサーション。
- モック backend で、`&self` の同時呼び出しの結果が順序によらず一致すること。
- plan cache 有効時の直列化。panic の分離。

### 実モデル（ignored）
- 複数スレッドで全ページを処理し、直列の結果とテキスト・行数が一致すること。

## 実装アプローチ
- **Red**: `Sync` アサーションと、`&self` API の同時呼び出しテスト。
- **Green**: backend を検出器側と認識器側に分け、内部可変は認識器の plan cache だけに閉じ込める。
- **Refactor**: 既存の `&mut self` メソッドを `&self` 版へ委譲する。

## 受け入れ基準の確認（spike）

- [x] 実装前 spike: 共有モデル構成の同時 1 / 2 / 3 / 4 のスループットとピーク RSS を `docs/eval/2026-12-15-perf-round2-results.md` に記録（synthetic 2 並列 +35.8%、drill +60.4% で +30% 基準を満たす）

## 見積もり
5 ストーリーポイント

## 技術的考慮事項
- 依存関係: 72、73、74（最終形で測るため）。PBI-75 と、スレッド予算を一緒に設計する。
- 未測定: 共有モデル構成での効果とメモリ。実装前の spike で確認することを勧める。複製エンジン構成の数値は上限の目安であって、共有構成の保証ではない。
- 同時処理中は検出器の intra-op スレッドと他ページの処理が CPU を取り合う。コア数の少ないホストでは効果が小さい可能性がある（推定）。

## 実装者向け注記

```bash
grep -n "pub fn recognize\|pub fn detect\|pub fn recognize_detected" src/lib.rs
grep -n "trait InferenceBackend" -A30 src/backend/mod.rs
```

確認済み（2026-12-15）: 公開メソッドはすべて `&mut self`。検出器 plan は `Arc<TypedRunnableModel>` で実行に `&mut` は不要。

### 着手手順（実装の直前まで確認済み、2026-12-15）

現状の構造（コード確認済み）:
- `OronoOcr` は `backend: Box<dyn InferenceBackend>` を持つ（`src/lib.rs`）。トレイトは `InferenceBackend: Send` で、`run_detector` / `run_recognizer` / `run_recognizer_batches` が `&mut self`（`src/backend/mod.rs`）。このため `Sync` にならない。
- `TractBackend`（`src/backend/tract.rs`）は検出器 `SharedPlan`（不変）、`recognizer_base`（不変）、`recognizer_fallback: [OnceLock<..>; 2]`（すでに内部可変で `Sync`）、`plans: BoundedCache`（唯一の可変状態）を持つ。

進め方:
1. spike（使い捨て、マージしない）: `run_*` を `&self` にし `plans` を `Mutex` で包んだ試作で、共有モデル 1 / 2 / 3 / 4 並列のスループットとピーク RSS を測り、`docs/eval/` に記録する。効果が +30% 未満なら設計を見直す。
2. `InferenceBackend: Send + Sync` とし、`run_*` を `&self` に変更する。mock backend（`src/backend/mod.rs` のテスト）も追従させる。
3. `plans` を `Mutex<BoundedCache>` にする。容量 0 では lock を取らない経路にする。
4. `OronoOcr` の `&self` 版 API を追加し、既存 `&mut self` メソッドを委譲に変える。
5. `const _: fn() = || { fn f<T: Send + Sync>() {} f::<OronoOcr>(); };` で境界を固定する。
6. ort backend は変更しない。`ort` feature のビルドでは `Sync` 境界を満たさない場合に備え、`#[cfg]` で型境界を分ける（既定ビルドを優先）。

## Definition of Done
- [x] README の使い方に追記し、CHANGELOG を更新する
- [ ] CI が通り main にマージされる
