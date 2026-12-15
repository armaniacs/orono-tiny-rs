# PBI: `recognize_pages_with` でページ供給イテレータの panic を `OronoError` に変換する

## ユーザーストーリー
`recognize_pages` に遅延読み込みのイテレータを渡す利用者として、ページの読み込み中に panic が起きても API 全体が unwind せず、エラーとして受け取りたい。ワーカーの panic を `OronoError` に変換するという約束を、供給側の panic でも守ってほしいからだ。

## ビジネス価値
- 「ワーカーの panic は `OronoError` に変換する」という PBI-80 の契約を、ページ取り出しの panic にも広げる。
- Mutex の poison や `std::thread::scope` からの再 panic を防ぎ、呼び出し側が結果を回収できるようにする。

## BDD受け入れシナリオ

```gherkin
Scenario: ページ供給イテレータが panic する
  Given next() が途中で panic するページイテレータと OronoOcr がある
  When recognize_pages_with で処理する
  Then 呼び出し元は panic せず、該当ページの結果として OronoError::Inference を受け取る

Scenario: 供給 panic の後も他のワーカーの結果を扱う
  Given next() が途中で panic するページイテレータと concurrency = 2 がある
  When 処理する
  Then 処理中だったページの結果は失われず、以降の供給は停止される（または設計で定めた扱いに従う）
```

## 受け入れ基準
- [x] `iter.next()` を `catch_unwind` で囲み、panic を `OronoError::Inference`（`WORKER_PANIC_PREFIX` 付き）へ変換する
- [x] 供給元 Mutex が poison しても `PoisonError::into_inner` で復帰し、`std::thread::scope` から再 panic させない
- [x] panic したページの index の扱い（次に割り当てるはずだった index に Err を返す、または供給を停止する等）を設計で決めて rustdoc に書く
- [x] panic する Iterator を使った単体テストを `src/pages.rs` に追加し、結果に `OronoError::Inference` が含まれることと、呼び出しが panic しないことを確認する
- [x] `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` / `cargo check --no-default-features` が通る

## テスト戦略（t_wadaスタイル）

### 単体（CI）
- `next()` が 2 ページ目で panic するテスト用 Iterator を作り、`recognize_pages_with` が panic せず、既に処理中のページの結果と Err が sink に届くことを確認する。
- panic 後の供給停止と、`PagesOptions::concurrency` 本のワーカーがすべて終了して呼び出しが戻ることを確認する。
- 空入力・通常入力の既存テストが変わらず通ることを確認する。

## 実装アプローチ
- **Red**: panic する Iterator を渡すテストを追加し、現行実装で `thread::scope` からの再 panic が起きることを確認する。
- **Green**: ワーカーの `next()` を `catch_unwind` で囲み、panic をエラー結果にして供給を止める。必要なら供給元のロックを poison 復帰可能にする。
- **Refactor**: ページ処理の panic 変換と同じエラー生成ヘルパーを使い、エラーメッセージの形式を揃える。

## 見積もり
2 ストーリーポイント

## 技術的考慮事項
- 依存関係: PBI-80（`recognize_pages` / `recognize_pages_with`、未マージのローカルブランチ `feat/pbi-80-recognize-pages-api`）。
- PBI-81（`Break` の停止フラグ）と同じ `src/pages.rs` のワーカーループを触るため、着手順は PBI-81 の後ろにする。
- panic 後にイテレータを継続できるとは限らないため、供給停止を既定動作にするのが安全。index の扱いは rustdoc とテストで固定する。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '120,150p' src/pages.rs
```

確認済み（2026-12-15）: `src/pages.rs` の 124-129 行目の `iter.next()` は `catch_unwind` の外にあり、133-142 行目は `recognize_shared` の panic だけを捕捉している。`source` は `Mutex<Enumerate<I::IntoIter>>` で、worker の panic は `thread::scope` から再 panic される。

### 実装手順
1. Red: panic する Iterator を渡す単体テストを追加する。
2. Green: `iter.next()` を `catch_unwind` で囲み、panic 時は供給を停止して `OronoError::Inference` を結果として送る。Mutex の poison は `into_inner` で復帰する。
3. panic 時の index と、処理中のページの結果をどう扱うかを実装と rustdoc に合わせる。
4. 必須チェックを実行する。

### 落とし穴
- `catch_unwind` は `AssertUnwindSafe` を使うことになる。panic 後にイテレータを再利用しない設計にし、安全性の前提をコメントに書く。
- `next()` の panic 中に供給元の Mutex が poison されるため、他のワーカーがロックを取る経路でも poison 復帰が必要になる。
- 供給停止時に `result_tx` が drop され、main 側の `recv` が終了することを確認する。worker が stop 待ちで残らないようにする。

## Definition of Done
- [x] panic するイテレータのテストと既存テストが通り、必須チェックが通る
- [x] rustdoc に panic 時の index と供給停止の契約が書かれている
- [x] CI が通り main にマージされる
