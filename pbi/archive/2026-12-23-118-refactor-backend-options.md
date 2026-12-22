# PBI: `create_backend` の位置引数を `BackendOptions` にまとめる（refactor）

## ユーザーストーリー
保守担当者として、バックエンド生成の引数が `Option<usize>` 3 連続で取り違え可能な状態をやめたい。設定項目が増えるたびに呼び出し側と定義側の両方を直す必要もある。

## 優先度
- 順位: 14 / 20（RICE 0.80）
- 根拠: 型で取り違えを防げる小粒の保守性改善。`holistic-code-improvement` 2026-12-23 ラウンド C11。

## BDD受け入れシナリオ

```gherkin
Scenario: 設定からバックエンド生成オプションへの変換は 1 箇所
  Given OronoConfig がある
  When BackendOptions を作る
  Then intra_threads / plan_cache_capacity / detector_threads が対応するフィールドへ写る

Scenario: 呼び出し側は名前付きフィールドで渡す
  Given バックエンドを生成する
  When create_backend を呼ぶ
  Then 位置引数の取り違えが型で起こり得ない
```

## 受け入れ基準
- [x] `BackendOptions`（`intra_threads` / `plan_cache_capacity` / `detector_threads`）を定義する
- [x] `OronoConfig` からの変換を 1 箇所に置く
- [x] `create_backend` の引数を `(runtime, bundle, options)` にする
- [x] 既存の挙動・エラー文言は不変
- [x] 呼び出し側（lib.rs）とテストを更新する

## テスト戦略
- 単体（config/backend）: 変換の全フィールド対応を固定する。
- 回帰: 既存の構築テスト。

## 見積もり
2 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオがテストで確認される
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API は不変
- [x] CHANGELOG 更新
