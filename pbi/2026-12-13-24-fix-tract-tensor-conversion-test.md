# PBI: tract テンソル変換テストの実効性向上（異常系と前提の明示）

## レビュー指摘

- `R-08`（Suggestion #5）: `tensor_from_slice_matches_legacy_array_conversion` は、旧経路 `Array → Tensor` も内部で同じ aligned copy（`from_datum` → `from_raw_dt_align`）を通るため、実質同一関数の比較に近く、tract 更新時の意味変化を検出できない（`src/backend/tract.rs:449-462`）。
- 現状のテストは「`Tensor::from_shape` が `Array4/Array3 → Tensor` とバイト一致する」ことしか表明しておらず、長さ不一致・dtype 不一致といった異常系は未固定。

## ユーザーストーリー

ライブラリメンテナとして、tract のバージョン更新時にテンソル変換の前提が変わったらテストで気づきたい、なぜなら `Tensor::from_shape` の暗黙の期待（長さ検証・alignment・dtype）に依存したコードを書いているから

## ビジネス価値

- 変換テストが「同経路比較である」ことをコメントで明示し、テストの意味を偽らない
- 長さ不一致・dtype 不一致・0 次元で `Err` になることを固定し、tract 更新時の契約変更を検出する
- 測定方法: 異常系テストが Red になり得ることを変異で確認

## BDD受け入れシナリオ

```gherkin
Scenario: 形状とデータ長が一致しない入力はエラーになる
  Given shape=[2,3,4,5] に対して要素数 100 の Vec がある
  When  Tensor::from_shape で変換する
  Then  Err が返り、パニックしない

Scenario: dtype が異なる入力はエラーになる
  Given f32 の shape に対して bool のスライスを渡す
  When  Tensor::from_shape で変換する
  Then  Err が返る（またはコンパイル時に型で拒否される）

Scenario: 正常系のバイト一致は従来どおり確認される
  Given f32 と bool の正常な入力がある
  When  Tensor::from_shape と旧 Array 経路で変換する
  Then  shape とバイト列が一致する
```

## 受け入れ基準

- [x] 長さ不一致（要素数不足・過剰）で `Tensor::from_shape` が `Err` を返すテストを追加する
- [x] 0 要素（`shape` に 0 を含む）の扱いをテストで固定する
- [x] 既存のバイト一致テストを維持しつつ、「旧経路も同じ aligned copy を通るため同経路比較である」旨をコメントに明記する
- [x] テストの意図が「tract 更新時の契約検出」であることをテスト名またはコメントで示す
- [x] 公開 API・`OronoError` の型・既存テストに変更なし（総数は他 PBI 追加分を含む 109 passed）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- なし（テンソル変換の単体契約）

### 統合テスト

- 実モデル参照テスト（`#[ignore]`）が引き続きパスすること（変換経路の回帰確認）

### 単体テスト

- 長さ不一致（短い / 長い）
- `shape` に 0 を含む場合
- f32 / bool の正常系バイト一致（既存）
- `Tensor::from_shape` が失敗したときに `OronoError::Inference` へ `map_err` されていること（呼び出し側のエラーメッセージ確認）

## 実装アプローチ

- **Outside-In**: 異常系テストを先に書き、現行実装で `Err` になることを確認する（Green から開始。`Err` にならなければ実装の前提が違うので調査）
- **Red-Green-Refactor**: テスト追加 → コメント整備 → 既存テスト名の意図明確化
- **リファクタリング**: テスト名を `tensor_from_shape_matches_legacy_bytes_and_rejects_mismatch` など、表明内容が分かる名前にする

## 見積もり

1 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし
- テスタビリティ: `Tensor::from_shape` は `data.len() == shape.iter().product()` を `ensure!` で検証する（tract-data 0.23.11 の `from_shape_align`）
- 非機能要件: なし
- 注意: PBI-23（CTC 等価テスト）とは別ファイルだが、PBI-27（到達不能分岐の削除）と同一ファイル・同一テストモジュールを触るため、同時着手時はコンフリクトに注意
- 補足: 「実モデルでの意味のあるガード」は PBI-25（バケット等価性）が担う。本 PBI は変換契約の検出に責務を限定する

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# 既存テストを確認
sed -n '442,465p' src/backend/tract.rs
# tract 側の長さ検証を確認
grep -rn "pub fn from_shape" -A 16 \
  ~/.cargo/registry/src/*/tract-data-0.23.11/src/tensor.rs | head -30
# 呼び出し側の map_err を確認
grep -n "invalid koume input shape\|invalid recognizer input" -B 3 -A 2 src/backend/tract.rs
```

確認済み（2026-12-13）: 既存テストはバイト一致のみ。`Tensor::from_shape` は `ensure!(data.len() == product, ...)` で検証し `Err` を返す。

### 実装手順

1. 長さ不一致・0 要素のテストを追加し、現行で `Err` になることを確認する。
2. 既存テストに「同経路比較」である旨のコメントを追加する。
3. テスト名を表明内容に合わせて改名する。
4. `cargo test` と実モデル参照テスト（`#[ignore]`）を実行する。

### 落とし穴

- dtype 不一致は `Tensor::from_shape::<T>` の型で決まるため、「dtype 不一致で Err」を作るには `from_raw_dt_align` 相当を直接使うか、`as_bytes()` 比較で代替する。無理に API を増やさない。
- 0 要素テンソルは `to_plain_array_view` の `from_shape(&[], ...)` 分岐と関係する。`as_slice()` が `Some(&[])` になることを確認しておく（PBI-27 の前提）。
- テストを増やすだけで実装を変えない。`Tensor::from_shape` をラップする独自関数を導入しない（公開しない・依存を増やさない）。

## 実装結果（2026-12-13）

- コミット: `9a24ec2 test(tract): pin tensor conversion contracts for upstream upgrades`
- 本番コード変更なし。`src/backend/tract.rs` のテストのみ。
- `tensor_from_slice_matches_legacy_array_conversion` を `tensor_from_shape_matches_legacy_array_bytes` へ改名し、旧 `Array → Tensor` 経路も同じ aligned copy を通る「同経路比較」であることをコメントで明示。
- 追加テスト:
  - `tensor_from_shape_rejects_data_length_mismatch`（f32 の不足・過剰、bool マスクの不足・過剰）
  - `tensor_from_shape_accepts_zero_element_shapes`（`[0, 3]` と空データ、0 次元でも長さ検証は効くこと）
  - `tensor_from_shape_dtype_follows_element_type`（dtype は要素型で決まり、`from_shape` 単体では dtype 不一致 `Err` を作れないこと）
- 検証: `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test`（109 passed, 7 ignored）。

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする
- [x] テストが「同経路比較」であることがコメントで明示されている
- [x] テストカバレッジが基準を満たす（単体）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [ ] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
