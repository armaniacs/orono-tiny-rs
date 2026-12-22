# PBI: tract/ort の入力テンソル形状とエラー文言を契約モジュールに統一する（fix）

## ユーザーストーリー
保守担当者として、2 つのバックエンドで同じ入出力契約が別々のリテラルと文言で書かれていてほしいくない。片方だけ直すと runtime によってエラーメッセージや形状がずれるからだ。

## 優先度
- 順位: 5 / 20（RICE 2.00）
- 根拠: 小さな変更でドリフト源を消せる。`holistic-code-improvement` 2026-12-23 ラウンド C9。

## BDD受け入れシナリオ

```gherkin
Scenario: 検出器の入力形状は 1 箇所で定義される
  Given tract と ort の両方のバックエンドがある
  When 検出器の入力テンソルを構築する
  Then 形状は共有の定義から取られ、リテラルの重複がない

Scenario: 同じ失敗は同じ文言になる
  Given 不正な長さの検出器入力を渡す
  When 各バックエンドで実行する
  Then 返るエラーはどちらも "invalid koume input: ..." の形式である
```

## 受け入れ基準
- [ ] `detector_input_shape()` / `detector_valid_shape()` を `backend/mod.rs` に定義し、tract/ort 両方が使う
- [ ] 入力・出力・推論失敗の文言フォーマットを共有ヘルパ（`input_error` / `inference_error`）に統一する
- [ ] 書式は `{err}`（Display）に揃え、`{err:?}` との混在をなくす
- [ ] 公開 API・エラー variant は変更しない（文言の統一のみ）
- [ ] 既存テストが通る

## テスト戦略
- 単体（backend/mod）: 共有ヘルパの文言を固定する。
- 回帰: 検出・認識の既存テストと e2e 契約テスト。

## 見積もり
2 ストーリーポイント。

## Definition of Done
- [ ] 全 BDD シナリオがテストで確認される
- [ ] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [ ] 公開 API は不変
- [ ] CHANGELOG 更新
