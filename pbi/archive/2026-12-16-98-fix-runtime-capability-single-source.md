# PBI: ランタイムのコンパイル可否とオプション対応を `RuntimeKind::capabilities()` に集約する

## ユーザーストーリー
メンテナとして、ランタイムごとの feature 有効判定と設定オプションの対応可否を1箇所で管理したい。現在 `config.rs`・`lib.rs`・`backend/mod.rs` に `RuntimeKind` の match と `#[cfg(feature = ...)]` が分散しており、ランタイム追加や設定追加のたびに複数箇所を同期する必要があるからだ。

## ビジネス価値
- `RuntimeKind` にランタイムを追加・変更するときの変更点を1つの能力定義に集約する。
- コンパイル可否と設定検証の条件が同じ情報源を参照するため、片方だけ更新する不整合を防ぐ。
- 既存の公開 API・エラー種別・エラー文言・feature 挙動は変えない。

## 優先度
- 順位: 3 / 3
- RICEスコア: 1.20（Reach=3 / Impact=1 / Confidence=0.8 / Effort=2 SP）
- 根拠: 将来のランタイム追加・オプション追加の保守コストを下げる内部改善。既存の振る舞いはテストで固定できる。

## BDD受け入れシナリオ

```gherkin
Scenario: ビルドに含まれないランタイムは従来どおり UnsupportedRuntime になる
  Given tract feature を無効にしたビルドで RuntimeKind::Tract を選ぶ
  When OronoOcr を構築する
  Then UnsupportedRuntime(Tract) が返る

Scenario: ランタイムに合わないオプションは従来どおり InvalidConfig になる
  Given RuntimeKind::Tract で intra_threads を指定する
  When OronoConfig::validate を呼ぶ
  Then InvalidConfig が返る
```

## 受け入れ基準
- [x] `src/types.rs` に crate 内部の `RuntimeCapabilities` と `RuntimeKind::capabilities()` を追加し、`compiled` / `intra_threads` / `plan_cache_capacity` / `detector_threads` を定義する
- [x] `OronoConfig::validate` のランタイム別オプション検証が `capabilities()` を参照する
- [x] `OronoOcr::ensure_runtime_compiled` が `capabilities().compiled` を参照する
- [x] `create_backend` が `capabilities().compiled` を入口で確認する
- [x] `RuntimeKind::Tract` / `Ort` の能力表と `cfg!(feature = ...)` の対応を単体テストで確認する
- [x] `cargo check --no-default-features`、`cargo check --features ort`、`cargo check --no-default-features --features ort` と既存テストが通る
- [x] 公開 API と既存のエラーメッセージは変更しない

## テスト戦略（t_wadaスタイル）

### 単体テスト
- `RuntimeKind::Tract.capabilities()` と `RuntimeKind::Ort.capabilities()` の各フラグが期待値と `cfg!(feature = ...)` に一致することを確認する。
- 既存の `config.rs` テスト（`intra_threads` / `plan_cache_capacity` / `detector_threads` の拒否）と `lib.rs` のランタイムテストを維持する。

### feature 組み合わせ
- `--no-default-features`、`--features ort`、`--no-default-features --features ort` で `cargo check` / `cargo test` の対象を確認する。

## 実装アプローチ
- **Red**: 能力表の単体テストを追加する。
- **Green**: `RuntimeCapabilities` / `RuntimeKind::capabilities()` を追加し、`validate`・`ensure_runtime_compiled`・`create_backend` を置き換える。
- **Refactor**: 既存のエラー文言と feature cfg の重複を整理し、公開型のドキュメントを維持する。

## 見積もり
2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-97（同じ `src/lib.rs` を触るため直列）。
- `RuntimeKind` は `#[non_exhaustive]` だが、クレート内の `capabilities()` の match は将来 variant 追加時にコンパイラが更新を強制する。
- `cfg!(feature = ...)` は const fn 内で利用でき、公開 API には `RuntimeCapabilities` を出さない（`pub(crate)`）。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "RuntimeKind::Tract\|RuntimeKind::Ort\|ensure_runtime_compiled" src/config.rs src/lib.rs src/backend/mod.rs
```

確認済み（2026-12-16）: 変更前は `src/config.rs:264-286`、`src/lib.rs:426-448`、`src/backend/mod.rs:279-318` に個別の判定があった。現在は `RuntimeKind::capabilities()` 経由に統一済み。

### 実装手順
1. `types.rs` に `RuntimeCapabilities` と `RuntimeKind::capabilities()`、対応テストを追加する。
2. `config.rs` のオプション可否判定を `capabilities()` 参照へ置き換える。
3. `lib.rs` の `ensure_runtime_compiled` と `backend/mod.rs` の `create_backend` の入口を `capabilities().compiled` に置き換える。
4. 全 feature 組み合わせで check / test / clippy を実行する。

### 落とし穴
- 既存のエラー文言（`intra_threads is only supported by the ort runtime...` 等）や `UnsupportedRuntime(runtime)` の値を変えない。
- `RuntimeKind` の public な `#[non_exhaustive]` と `Default` 実装の挙動（`tract` 既定）を維持する。
- `OronoConfig::validate` はオプション対応可否のみを検査し、ランタイムのコンパイル可否は検査しない（`UnsupportedRuntime` は `OronoOcr` 構築時の `ensure_runtime_compiled` と `create_backend` で返る）。

## Definition of Done
- [x] 全 BDD シナリオが自動テストまたは feature 検証で固定されパスする
- [x] ランタイム能力の定義が1箇所に集約されている
- [x] 公開 API・エラー文言・既定挙動が変わっていない
- [x] 必須チェックと feature 組み合わせが通る
- [x] コードレビュー完了
- [x] ドキュメント（必要に応じ CHANGELOG）更新済み
