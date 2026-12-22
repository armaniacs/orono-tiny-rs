# PBI: テスト fixture（語彙・疑似乱数）を共通モジュールへ集約する（refactor）

## ユーザーストーリー
保守担当者として、同じ 8,708 エントリの語彙や同じ LCG が各テストモジュールに複製されていてほしいくない。`VOCAB_SIZE` や契約が変わったときに N 箇所を直すのは漏れの温床になる。

## 優先度
- 順位: 11 / 20（RICE 1.25）
- 根拠: 低リスクのテスト保守性改善。`holistic-code-improvement` 2026-12-23 ラウンド C19。

## BDD受け入れシナリオ

```gherkin
Scenario: 語彙 fixture は 1 実装
  Given 単体テストが有効な語彙を必要とする
  When test_support::vocab を使う
  Then 8,708 エントリ・index 0 空の契約を満たす

Scenario: 疑似乱数は 1 実装
  Given 数値テストが決定的な入力を必要とする
  When test_support::pseudo_random を使う
  Then 同じ seed で同じ列が得られる
```

## 受け入れ基準
- [x] `src/test_support.rs`（`#[cfg(test)]`）に語彙と LCG を置く
- [x] `lib.rs` / `ort.rs` / `backend/mod.rs` / `tract/tests.rs` の語彙複製を共通化する
- [x] `tract/profile.rs` / `tract/rewrite.rs` の同一 LCG を共通化する
- [x] 統合テスト（`tests/`）は別コンパイル単位なので対象外とし、既存の fixture を維持する
- [x] 既存テストがすべて通る

## テスト戦略
- 回帰: `cargo test --lib` 全体。fixture の内容は既存と同一に保つ。

## 見積もり
2 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオが確認される
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API は不変
- [x] CHANGELOG 更新
