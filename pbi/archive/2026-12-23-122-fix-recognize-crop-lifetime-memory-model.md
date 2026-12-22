# PBI: 認識パイプラインの crop を早期解放し予算式を `MemoryModel` に集約する（fix）

## ユーザーストーリー
保守担当者として、認識中のメモリ保持と予算式の意味を 1 箇所で把握したい。全行の crop が最後まで残り、同じ「入力+logits」を 3 系統の式で計算しているため、変更のたびに複数箇所を同期している。

## 優先度
- 順位: 3 / 20（RICE 2.40）と 12 / 20（RICE 1.07）を統合（同一ファイル・同一目的のため PBI-122）
- 根拠: ピーク保持量を下げ、予算の単一情報源を作る。`holistic-code-improvement` 2026-12-23 ラウンド C4 + C5。

## BDD受け入れシナリオ

```gherkin
Scenario: バッチ投入後に crop を手放す
  Given 複数バッチに分かれる行数と plan cache のページ
  When 認識を実行する
  Then 各バッチの pack 後に対応する crop は解放され、結果は従来と一致する

Scenario: 予算式は 1 つのモデルに集約される
  Given 任意の batch と frames
  When item / request / working-set の各バイト数を求める
  Then 計算は MemoryModel の 1 実装だけを通り、既存の境界テストと同じ値を返す
```

## 受け入れ基準
- [x] `MemoryModel::{item_bytes, request_bytes, estimated_request_bytes}` に 3 式を集約する
- [x] `decode_batch_output` は crop ではなく `crop_frames` を受け取る
- [x] pack 済みバッチの crop は推論前に `take()` で解放する
- [x] retained 予算が「crop 集合」と「1 リクエスト」に独立適用されることを doc に明記する（合算しない既存挙動は変えない）
- [x] 出力・エラー・公開 API は不変で、既存テストが通る

## テスト戦略
- 回帰: 認識の等価性・予算境界・バッチ計画テスト一式。
- 単体: `MemoryModel` の値を既存の期待値で固定する。

## 見積もり
5 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオが確認される
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API・挙動は不変
- [x] CHANGELOG 更新
