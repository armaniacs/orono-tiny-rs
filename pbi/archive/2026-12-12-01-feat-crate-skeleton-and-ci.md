# PBI: クレート骨組み・公開 API 型定義・feature 設計・CI 基盤

## ユーザーストーリー

Rust 開発者および `pdfukei` メンテナとして、純 Rust で既定ビルドが通る `orono-tiny` クレートの骨組みと公開 API 型・CI チェックがほしい、なぜなら後続のスパイクや各機能実装を安全かつ並行して進められる基盤が必要だから

## ビジネス価値

- 既定ビルドの純 Rust 制約・公開 API 契約・ライセンスメタデータ（`MIT OR Apache-2.0`）を最初のコミットから CI で自動検証できる
- 測定方法: GitHub Actions で `cargo fmt` / `cargo clippy` / `cargo test` および feature マトリクス（`--no-default-features` / `default`）が全緑で通ること

## BDD受け入れシナリオ

```gherkin
Scenario: 純 Rust の既定ビルドとテストがネイティブ依存なしで成功する
  Given `orono-tiny` クレートの公開型と `OronoOcr` の最小骨組みが用意されている
  When 利用者が追加のネイティブライブラリなしで `cargo test` を実行する
  Then ビルドと全テストがエラーなく完了する
  And `Orientation`、`DetectedLine`、`TextLine`、`OronoConfig`、`OronoError` が公開 API として利用できる

Scenario: 不正な設定値で `OronoConfig` を検証すると明示的なエラーを返す
  Given 検出スコア閾値が 0.0〜1.0 の範囲外、または最大バッチサイズが 0 の `OronoConfig` を作成する
  When 設定値のバリデーションを実行する
  Then パニックせず `OronoError::InvalidConfig` が返る
```

## 受け入れ基準

- [x] `Cargo.toml` がクレート名 `orono-tiny`、ライセンス `MIT OR Apache-2.0`、リポジトリ URL `https://github.com/armaniacs/orono-tiny-rs` を持つ
- [x] `default`、`tract`、`ort`、`download` の Cargo feature が設計書どおり定義されている
- [x] 公開 API 型（`Orientation`、`DetectedLine`、`TextLine`、`ModelBytes`、`OronoConfig`、`OronoError`、`OronoOcr`）が `pdfukei` に依存せず定義されている
- [x] 内部推論境界トレイト `InferenceBackend` が `crate` 内部で定義され、テスト用モックを差し込める
- [x] `.github/workflows/ci.yml` で `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`、`cargo check --no-default-features` が実行される

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 外部クレート視点の結合テスト（`tests/public_api.rs`）で、公開型・デフォルト設定・エラー型が想定どおりインポート・構築できることを検証する

### 統合テスト

- モック `InferenceBackend` を注入して `OronoOcr` のライフサイクル（設定検証・エラー伝播）を検証する

### 単体テスト

- `OronoConfig::default()` の既定値（`det_score_threshold == 0.85`、`det_min_area == 8`、`max_batch_size == 32`、`verify_sha256 == true`）
- `OronoConfig::validate()` の境界値（`0.0`、`1.0`、負数、`NaN`、`max_batch_size == 0`）
- `OronoError` の `Display` 出力および `std::error::Error` 実装

## 実装アプローチ

- **Outside-In**: まず `tests/public_api.rs` に公開 API の利用テストを書き失敗を確認してから、`src/lib.rs`・`src/config.rs`・`src/error.rs`・`src/types.rs`・`src/backend.rs` を実装する
- **Red-Green-Refactor**: 設定バリデーションと型設計を小さな TDD サイクルで進める
- **リファクタリング**: グリーン後に doc comment とモジュール境界を整理する

## 見積もり

3 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし（最優先の基盤 PBI）
- テスタビリティ: `InferenceBackend` トレイトを `pub(crate)` で切り出し、実 ONNX モデルなしでパイプラインのテストを可能にする
- 非機能要件: `image` クレートの不要な画像フォーマット feature を絞ってビルド時間を抑える（テスト用に PNG 程度を有効化）

## 実装者向け注記

### 現状コードの確認

着手前に既存のファイル構成を確認する。

```sh
ls -la
cat docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md
```

現時点では `Cargo.toml` および `src/` は未作成である。

### 実装手順

1. `Cargo.toml` を作成し、メタデータ・依存（`image`、`thiserror`）・feature 枠（`default`、`tract`、`ort`、`download`）を定義する（この段階では `tract`/`ort`/`download` の重い実依存は PBI-002/006/007 に合わせて段階導入するか、feature ゲートで空定義に留める）。
2. `tests/public_api.rs` を先に書き、`cargo test` が失敗する（Red）ことを確認する。
3. `src/types.rs`、`src/config.rs`、`src/error.rs`、`src/backend.rs`、`src/lib.rs` を実装し、テストをグリーンにする。
4. `.github/workflows/ci.yml` を追加し、ローカルで `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`、`cargo check --no-default-features` をすべて通す。

### 落とし穴

- `OronoConfig` や公開 enum に `#[non_exhaustive]` を付けると、`Struct { .. }` 初期化ができなくなる。ビルダーやメソッド経由にするか、設計上の使い勝手を揃えること。
- `Cargo.toml` の `default` feature にネイティブ依存クレートを誤って入れないこと。

## Definition of Done

- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] `cargo fmt` / `cargo clippy` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
