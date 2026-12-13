# PBI: 到達不能な「not contiguous」エラー分岐の削除

## レビュー指摘

- `R-04`（Suggestion #1）: `to_plain_array_view` は tract 0.23.11 の `plain_view.rs` で `ArrayViewD::from_shape_ptr`（C-order 固定ストライド）を返すため、`as_slice()` は常に `Some`。`src/backend/tract.rs:186-187` と `:416-419` の「not contiguous」分岐は到達不能。
- 旧実装の `iter().copied().collect()` も非連続には到達し得なかったため、等価なデッドコードを増やしただけになっている。

## ユーザーストーリー

ライブラリメンテナとして、起こり得ないエラー経路を残さずに「なぜ `as_slice()` を使ってよいか」をコード上で示したい、なぜなら到達不能な防御はテストできず、将来の読み手に誤った前提（非連続があり得る）を教えるから

## ビジネス価値

- 出力フラット化の前提がコードとコメントで説明され、tract 更新時の確認ポイントが明確になる
- カバレッジの空振り（到達不能分岐）を減らし、エラー型の意味を保つ
- 測定方法: 実モデル参照テストと合成頁 CER が不変であること

## BDD受け入れシナリオ

```gherkin
Scenario: 出力フラット化の結果が現行と一致する
  Given 実モデルで検出・認識を実行できる環境がある
  When  出力をフラット化する
  Then  text_logits / logits のベクトルが現行実装と完全一致する

Scenario: 到達不能なエラー経路が消えている
  Given リポジトリのソースがある
  When  "not contiguous" を検索する
  Then  "not contiguous" というエラー生成が存在しない（契約違反は汎用 `OronoError` で返し、panic しない）

Scenario: tract を更新したときの前提がコメントで分かる
  Given 実装者が as_slice の前提を確認する
  When  src/backend/tract.rs を読む
  Then  to_plain_array_view が C-order ビューを返す根拠と、tract 更新時の再確認事項が書かれている
```

## 受け入れ基準

- [x] 到達不能な「not contiguous」分岐を通常経路から外し、契約違反時は `OronoError` で返す（panic しない。`debug_assert!(view.is_standard_layout())` を置く）
- [x] `to_plain_array_view` が C-order ビューを返す根拠（tract 0.23.11 `tract-data/src/tensor/plain_view.rs` の `to_array_view_unchecked`）をコメントに残す
- [x] 実モデル参照テスト（`#[ignore]`）と合成 10 頁の CER が不変
- [x] 公開 API・出力・性能に変更なし
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 実モデル参照テスト（既存の `#[ignore]` テスト）で出力一致を確認
- 合成 10 頁の頁別 CER が 0.00pt 差分

### 統合テスト

- なし（バックエンド内部の整理）

### 単体テスト

- 既存の `tensor_from_slice_matches_legacy_array_conversion` を維持（PBI-24 で異常系を追加）
- 出力長と shape 検証（`validate_koume_text_logits_shape` / `validate_kibinago_logits_shape`）が引き続き先に働くことのテストがあることを確認

## 実装アプローチ

- **Outside-In**: 現行で出力一致テストが Green であることを確認してから編集
- **Red-Green-Refactor**: 2箇所を削除 → `cargo test` → 実モデル参照テスト
- **リファクタリング**: 必要なら `fn flatten_plain_f32(view) -> Vec<f32>` の小関数に寄せる（任意）

## 見積もり

1 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし（PBI-24 と同じファイルを触るため、同時着手時はコンフリクトに注意）
- テスタビリティ: 到達不能分岐の削除なので新規テストは不要。既存の実モデル参照テストが担保
- 非機能要件: `as_slice().to_vec()` の一括コピーは維持する（性能特性を変えない）

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# 到達不能分岐を確認
grep -n "not contiguous" src/backend/tract.rs
# tract 側の前提を確認（C-order ビュー生成）
grep -rn "fn to_array_view_unchecked" -A 8 \
  ~/.cargo/registry/src/*/tract-data-0.23.11/src/tensor/plain_view.rs
# 依存バージョンを固定しているか確認
grep -n "tract" Cargo.lock | head
```

確認済み（2026-12-13）: `src/backend/tract.rs:186-187`（koume）と `:416-419`（kibinago）に分岐あり。tract-data 0.23.11 の `PlainView::to_array_view_unchecked` は `ArrayViewD::from_shape_ptr` を使用。

### 実装手順

1. 現行で `cargo test` と実モデル参照テストが Green であることを確認する。
2. `Ok(view.as_slice().to_vec())` の形へ単純化し、根拠コメントを追加する。
3. `cargo test` / 実モデル参照テスト / 合成 10 頁 CER を再確認する。

### 落とし穴

- `as_slice().expect(...)` に置き換えるとパニック方針（PBI-20 と同根）に反する。`debug_assert` と汎用 `OronoError` のフォールバックを残す。
- `to_plain_array_view` が `Err` を返すケース（non-plain storage / dtype 不一致）は既に `map_err` で処理済み。そこまで消さない。
- tract のバージョンを上げる際は `plain_view.rs` の実装を再確認する（Cargo.lock で固定されている前提）。

## 実装結果（2026-12-13）

- 本番コード: `src/backend/tract.rs`
- `plain_view_slice` ヘルパを追加。`debug_assert!(view.is_standard_layout())` の後、`as_slice()` が `None` の場合は汎用の `OronoError::Inference`（「C-order contract violated」）を返す。panic はしない。
- ヘルパの doc comment に、tract 0.23.11 の `to_plain_array_view` が `ArrayViewD::from_shape_ptr`（C-order 固定ストライド）を返す根拠と、tract 更新時の再確認事項を記載。
- 到達不能だった `koume output is not contiguous` / `recognizer output is not contiguous` の分岐を削除し、汎用の契約違反エラーに置き換えた。`to_plain_array_view` 自体の `Err`（`map_err`）は維持。
- 検証:
  - `grep -rn "not contiguous" src/` → 0 件
  - 実モデル参照テスト（`ORONO_E2E_PAGE=eval-local/synthetic/mixed/page_01.png`、mixed 頁）→ 1 passed（4.0s）
  - 合成 10 頁 `eval_bench`: 全体平均 CER `13.83%`、`vertical_ruby` `67.57%` で、文書化済みベースラインと一致（0.00pt 差分）
  - `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test`

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする
- [x] 到達不能分岐が削除され、根拠コメントが残っている
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
