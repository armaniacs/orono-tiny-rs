# PBI: ページワーカーが待機前にページ画像を解放する（fix）

## ユーザーストーリー
複数ページを同時処理する運用者として、ワーカーが次ページの許可を待つ間も前ページの画像を保持し続けないでほしい。`PagesOptions::concurrency` で画像の同時保持を制限していても、待機中のワーカーが 1 枚多く抱えると、メモリ予算の意味が薄れるからだ。

## 優先度
- 順位: 1 / 20（RICE 3.20）
- 根拠: 1 SP で、待機中の画像保持を確実に消せる。`holistic-code-improvement` 2026-12-23 ラウンド C18。

## BDD受け入れシナリオ

```gherkin
Scenario: 結果送信後の待機中はページ画像を保持しない
  Given ページ画像の生存数を観測できるテスト用ページと、concurrency 1 のエンジンがある
  When 最初のページの結果を sink が受け取る
  Then その時点で生存しているページ画像は 0 枚である

Scenario: 既存の同時保持数と結果は変わらない
  Given 8 ページの入力がある
  When concurrency 2 で recognize_pages を実行する
  Then 画像の同時保持数は 2 以下で、全ページの結果が入力順に返る
```

## 受け入れ基準
- [x] ワーカーは `recognize_shared` の結果を送信する前にページ画像を drop する
- [x] concurrency 1 で sink が結果を受けた時点の生存画像数が 0 であるテストを追加する
- [x] 既存の `held_images_never_exceed_concurrency` / `break_stops_new_pages_and_waits_for_in_flight_ones` が通る
- [x] 公開 API・出力・エラー順序は変更しない

## テスト戦略
- 単体（pages）: `TrackedPage` と sink 内の生存数検査で早期解放を固定する。
- 回帰: 既存の pages テスト一式。

## 見積もり
1 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオがテストとして実装されパスする
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API・挙動は不変
- [x] CHANGELOG 更新（内部整理として記載）
