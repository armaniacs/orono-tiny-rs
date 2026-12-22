# PBI: `PageSource` の停止フラグを分離し、`Break` がユーザーイテレータを待たないようにする（fix）

## ユーザーストーリー
`recognize_pages_with` の利用者として、`ControlFlow::Break` を返したら、遅い/ブロックするページ供給イテレータの `next()` が終わるまで待たされないでほしい。停止フラグとイテレータが同じ Mutex にあるため、停止が供給側の処理に引きずられている。

## 優先度
- 順位: 15 / 20（RICE 0.80）
- 根拠: 停止契約の堅牢性。`holistic-code-improvement` 2026-12-23 ラウンド C14。

## BDD受け入れシナリオ

```gherkin
Scenario: Break はブロック中の next() を待たない
  Given next() がチャネルでブロックするイテレータ
  When 別スレッドが next() を実行中に stop する
  Then stop は即座に戻り、進行中の取得結果は破棄される

Scenario: 停止後の供給はページを返さない
  Given 停止済みの PageSource
  When next_page を呼ぶ
  Then 何度呼んでも Stopped が返る
```

## 受け入れ基準
- [x] 停止フラグを `AtomicBool` に分離し、イテレータの Mutex と独立させる
- [x] stop 後に返ってきたページは破棄し、新規ページを開始しない
- [x] iterator の panic は従来どおり `Panic` を返して供給を止める
- [x] 既存の Break 契約テスト（in-flight 終了・新規開始なし）が通る
- [x] 公開 API は不変

## テスト戦略
- 単体（pages）: ブロックするイテレータで stop が即座に戻ること、競合したページが破棄されることを固定する。
- 回帰: 既存の `break_stops_new_pages_and_waits_for_in_flight_ones` 等。

## 見積もり
3 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオがテストとして実装されパスする
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API・挙動は不変
- [x] CHANGELOG 更新
