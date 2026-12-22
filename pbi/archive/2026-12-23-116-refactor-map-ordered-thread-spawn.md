# PBI: `map_ordered` のスレッド生成をチャンク全体で 1 回にする（refactor）

## ユーザーストーリー
保守担当者として、並列マップが要素数ぶんのスコープを繰り返し作らないでほしい。現在は `items.chunks(workers)` ごとに `thread::scope` を張り直すため、127 行ページでは 32 スコープ・約 128 スレッドを生成している。

## 優先度
- 順位: 16 / 20（RICE 0.67）
- 根拠: 効果は未計測だが、ホットパスで毎バッチ呼ばれる。`holistic-code-improvement` 2026-12-23 ラウンド C20。

## BDD受け入れシナリオ

```gherkin
Scenario: 並列マップはワーカー数ぶんだけスレッドを作る
  Given 128 要素の入力と workers 4
  When map_ordered を実行する
  Then 生成されるスレッド数は 4 以下である

Scenario: 結果順序と panic 隔離は変わらない
  Given 途中の要素が panic する入力
  When map_ordered を実行する
  Then 戻り値は入力順で、panic した要素だけが Err になる
```

## 受け入れ基準
- [x] `thread::scope` を 1 回だけ張り、チャンクごとのスコープ生成をなくす
- [x] 各要素の panic は従来どおりその要素の `Err(worker_panic)` に変換され、他の要素の結果を失わない
- [x] 結果順序・戻り値の型は不変
- [x] 既存の `map_ordered` テストが通る

## テスト戦略
- 単体（parallel）: スレッド数を観測するフック（`thread::current().id()` の集合など）で上限を検証する。
- 回帰: 既存の順序・panic テスト。

## 見積もり
3 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオがテストとして実装されパスする
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API・挙動は不変
- [x] CHANGELOG 更新
