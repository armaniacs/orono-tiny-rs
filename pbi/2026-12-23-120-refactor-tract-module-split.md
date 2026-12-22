# PBI: `backend/tract.rs` を cache / load / rewrite / tests に分割する（refactor）

## ユーザーストーリー
保守担当者として、2,800 行の tract バックエンドを責務ごとに読み分けたい。plan キャッシュ、モデル読み込み、グラフ書き換え、推論実行、テストが 1 ファイルに同居しており、変更のたびに無関係な 2,000 行をスクロールしている。

## 優先度
- 順位: 8 / 20（RICE 1.28）
- 根拠: 最も頻繁に触る backend の可読性改善。`holistic-code-improvement` 2026-12-23 ラウンド C6。

## BDD受け入れシナリオ

```gherkin
Scenario: 責務ごとのモジュール構成になる
  Given backend/tract.rs がある
  When 分割後をビルドする
  Then plan キャッシュは cache.rs、読み込みは load.rs、書き換えは rewrite.rs、テストは tests.rs にある

Scenario: テストのパスと挙動は変わらない
  Given 分割前のテストスイート
  When 分割後に実行する
  Then backend::tract::tests::* の名前で同じテストが通り、実モデル #[ignore] テストも維持される
```

## 受け入れ基準
- [ ] `BoundedCache` / `PlanKey` / `prebuild_slots` / `select_prebuild_keys` / `plan_cache_for` を `tract/cache.rs` へ移す
- [ ] モデル・plan の読み込み（`load_models`, `load_detector*`, `load_recognizer*`, 出力名検証）を `tract/load.rs` へ移す
- [ ] `rewrite_pairwise_max_reduces` を `tract/rewrite.rs` へ移す
- [ ] テストモジュールを `tract/tests.rs` へ移し、`#[cfg(test)] mod tests;` で同じパスを保つ
- [ ] `tract.rs` は `TractBackend` の状態・構築・実行に絞る
- [ ] 全テストと clippy が通る

## テスト戦略
- 回帰: `cargo test --lib backend::tract::`（通常 + `#[ignore]` は実モデル時）。
- 静的: `cargo clippy --all-targets -- -D warnings`。

## 見積もり
5 ストーリーポイント。

## Definition of Done
- [ ] 全 BDD シナリオが確認される
- [ ] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [ ] 公開 API・挙動は不変
- [ ] CHANGELOG 更新
