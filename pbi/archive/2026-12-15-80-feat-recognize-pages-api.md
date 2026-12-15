# PBI: 複数ページを同時に処理する便利 API を追加する（第 2 層）

## ユーザーストーリー
PDF や画像フォルダをまとめて OCR する利用者として、並列化の仕組みを自分で書かずに、ページ列を渡すだけで速く処理したい。途中経過も受け取りたい。

## ビジネス価値
- PBI-76（共有エンジン）の上に載せる薄い層で、標準ライブラリだけで実装する。
- 同時に抱えるページ数に上限を設け、PDF の遅延ラスタライズのような大量入力でもメモリを抑える。

## 前提と範囲
- 既定ビルド（tract）のみ。`ort` feature では実装せず、並列実行も行わない（逐次処理にフォールバックするか、API を提供しない。設計で決める）。
- 引き継ぎ可能な pull 型イテレータ（`'static`）は今回の範囲外。必要になったら別 PBI にする。

## BDD受け入れシナリオ

```gherkin
Scenario: 結果は 1 ページずつ処理した結果と同じ
  Given 既定設定の OronoOcr とページ画像の列
  When recognize_pages で処理する
  Then ページごとの結果は recognize の結果と一致し、入力の順に返る

Scenario: 途中経過の受け取りと中断
  Given recognize_pages_with にコールバックを渡す
  When あるページの完了時に Break を返す
  Then 新しいページの着手を止め、処理中のページの完了を待って戻る

Scenario: 途中のページのエラー
  Given 3 ページ目だけが上限を超える大きさの入力
  When 処理する
  Then 3 ページ目は InputTooLarge で、他のページは正常に処理される

Scenario: 空の入力
  When 0 ページを渡す
  Then 空の結果が返る

Scenario: 同時保持ページ数の上限
  Given concurrency = 2
  Then 同時に保持するページ画像は最大 2 枚
```

## 受け入れ基準
- [x] 追加 API の案（設計で確定し doc に書く）
  - `recognize_pages_with(&self, pages, &PagesOptions, sink)`。`sink` は完了ごとに `(index, Result<Vec<TextLine>, OronoError>)` を受け取り `ControlFlow` を返す
  - `recognize_pages(&self, pages, &PagesOptions) -> Vec<Result<Vec<TextLine>, OronoError>>`
  - `pages` は `IntoIterator<Item: Borrow<DynamicImage> + Send>`
  - `PagesOptions { concurrency, .. }` は `#[non_exhaustive]`。`concurrency` の既定値は PBI-76 / 75 のスレッド予算で決める
- [x] `std::thread::scope` で実装する（`'static` を要求しない）
- [x] 1 ページの失敗で全体を止めない。ワーカーの panic は `OronoError` に変換する
- [x] 同時に保持するページ数が `concurrency` を超えない。ピーク RSS を記録する
- [x] 4 データセット全ページで、`recognize` の繰り返しとテキスト・行数が一致する。スループットを記録する
- [x] `cargo test` / `clippy -D warnings` / `fmt` / `check --no-default-features` が通る

## テスト戦略（t_wadaスタイル）

### 単体（CI）
- モック backend で、結果の順序、エラーの分離、空入力、`Break` による中断、同時保持数の上限（モックで数える）。

### 実モデル（ignored）
- 全ページのテキスト・行数が `recognize` の繰り返しと一致すること。

## 実装アプローチ
- **Red**: モックでの順序・エラー・上限のテスト。
- **Green**: 入力をロックで守った 1 本の供給元から `concurrency` 本のワーカーが取り、結果をインデックス付きで sink に渡す。
- **Refactor**: `recognize_pages` を `recognize_pages_with` の集計版として実装する。

## 見積もり
3 ストーリーポイント

## 技術的考慮事項
- 依存関係: PBI-76（必須）、PBI-75（スレッド予算）。
- 検出と認識を重ねる案（旧 PBI-76）は、同時処理を入れた後の上積みが小さいと考え、今回は含めない（効果は未測定）。必要なら再計測して別 PBI にする。

## Definition of Done
- [x] README の使い方に追記し、CHANGELOG を更新する
- [x] CI が通り main にマージされる
