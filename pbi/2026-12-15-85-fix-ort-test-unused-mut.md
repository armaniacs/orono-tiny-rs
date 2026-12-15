# PBI: `ort` feature のテストで出る `unused mut` 警告を解消する

## ユーザーストーリー
メンテナとして、`--features ort` のテストビルドでも警告ゼロを保ちたい。PBI-76 で `TractBackend::run_detector` が `&self` になった結果、ort 側のテストに不要な `mut` が残り、`-D warnings` で落ちるからだ。

## ビジネス価値
- `--features ort` のテストビルドを警告なしに保ち、CI やローカル検証で `-D warnings` を適用できるようにする。
- 既定ビルドのテストでは見えない feature 組み合わせの劣化を防ぐ。

## BDD受け入れシナリオ

```gherkin
Scenario: ort feature のテストビルドに警告がない
  Given feature ort を有効にしたテストビルド
  When cargo check --features ort --tests を実行する
  Then unused mut 警告を含む警告が出ない

Scenario: 既定ビルドの挙動は変わらない
  Given 既定 feature のビルド
  When cargo test を実行する
  Then すべてのテストが従来どおり通る
```

## 受け入れ基準
- [x] `src/backend/ort.rs` の 322 行目の `let mut tract` から不要な `mut` を外す
- [x] `cargo check --features ort --tests` で警告が出ない
- [x] `ort` の実装と挙動を変えない（テストコードの `mut` のみ）
- [x] `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` / `cargo check --no-default-features` が通る

## テスト戦略（t_wadaスタイル）

### 確認
- `cargo check --features ort --tests` で警告が消えることを確認する。
- 可能な環境では `cargo clippy --features ort --all-targets -- -D warnings` も確認する（ORT の実行は不要）。

## 実装アプローチ
- **Red**: `cargo check --features ort --tests` で `unused_mut` 警告を確認する。
- **Green**: `let mut tract` を `let tract` にする。
- **Refactor**: 不要。

## 見積もり
1 ストーリーポイント

## 技術的考慮事項
- 依存関係: PBI-76（`InferenceBackend` の `&self` 化、未マージのローカルブランチ `feat/pbi-76-shared-engine-sync`）。
- `ort` feature の本番コードは変更しない。

## 実装者向け注記

### 現状コードの確認

```bash
cargo check --features ort --tests
grep -n "let mut tract" src/backend/ort.rs
```

確認済み（2026-12-15）: `src/backend/ort.rs:322` の `let mut tract` に対して `variable does not need to be mutable` 警告が出る。`TractBackend::from_bundle` はテスト用ヘルパーで、`run_detector` が `&self` になったため `mut` が不要になっている。

### 実装手順
1. `cargo check --features ort --tests` で警告を確認する。
2. `src/backend/ort.rs` の `let mut tract` を `let tract` に変更する。
3. 既定ビルドと ort feature のチェックを再実行する。

### 落とし穴
- `--features ort` は既定 feature（`tract`）も有効になる。`--no-default-features --features ort` の組み合わせは別途必要な環境で確認する。
- ort のテストは `#[ignore]` であり、この PBI ではテストを実行せずコンパイル警告だけを直す。

## Definition of Done
- [x] `cargo check --features ort --tests` が警告なしで通る
- [x] 既定ビルドの必須チェックが通る
- [ ] CI が通り main にマージされる
