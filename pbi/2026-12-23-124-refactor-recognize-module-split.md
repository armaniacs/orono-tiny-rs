# PBI: `recognize/mod.rs` を budget / plan / tests に分割する（refactor）

## ユーザーストーリー
保守担当者として、3,100 行の認識モジュールを関心ごとに読み分けたい。予算式、バッチ計画、pack/decode、ページ準備、実行、2,300 行のテストが同居しており、1 つの変更で無関係な範囲まで追う必要がある。

## 優先度
- 順位: 9 / 20（RICE 1.28）
- 根拠: ホットパスの中心モジュールの可読性改善。`holistic-code-improvement` 2026-12-23 ラウンド C7。

## BDD受け入れシナリオ

```gherkin
Scenario: 予算と計画がそれぞれのモジュールにある
  Given recognize モジュール
  When 分割後をビルドする
  Then 予算式とバイトモデルは budget.rs、グルーピングとバッチ計画は plan.rs にある

Scenario: テストのパスと挙動は変わらない
  Given 分割前のテストスイート
  When 分割後に実行する
  Then recognize::tests::* の名前で同じテストが通る
```

## 受け入れ基準
- [x] `MemoryModel` / 予算定数 / polygon 予算 / `MemoryBudget` / `inflight_window` を `recognize/budget.rs` へ移す
- [x] `Grouping` / `frame_bucket` / `PlannedBatch` / `BatchPlan` / `plan_batches` を `recognize/plan.rs` へ移す
- [x] テストモジュールを `recognize/tests.rs` へ移し、`#[cfg(test)] mod tests;` で同じパスを保つ
- [x] `recognize/mod.rs` はページ準備・pack/decode・実行・行検証に絞る
- [x] 全テストと clippy が通る

## テスト戦略
- 回帰: `cargo test --lib recognize::`（通常 + `#[ignore]` は実モデル時）。
- 静的: `cargo clippy --all-targets -- -D warnings`。

## 見積もり
5 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオが確認される
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API・挙動は不変
- [x] CHANGELOG 更新
