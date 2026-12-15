# PBI: `recognize_pages` 系の rustdoc を明確にし、ページ処理 panic のテストを追加する

## ユーザーストーリー
`recognize_pages` 系を使う利用者として、`sink` がどのスレッド・順序で呼ばれるか、ページを事前に読み込んだコレクションを渡した場合にメモリ上限がどうなるかを正確に知りたい。メンテナとして、ページ処理中の panic を `OronoError` に変換する分岐をテストで固定したい。

## ビジネス価値
- 同時数とメモリの説明が実装と一致し、利用者が誤ったメモリ見積もりをしないようにする。
- worker panic の変換経路がテストで守られ、将来のリファクタリングで panic が呼び出し元へ漏れるのを防ぐ。

## BDD受け入れシナリオ

```gherkin
Scenario: rustdoc で sink の呼び出し方を確認できる
  Given recognize_pages_with の rustdoc を読む
  When sink の呼び出しスレッドと順序を確認する
  Then 呼び出しスレッドで完了順に呼ばれることが書かれている

Scenario: ページ処理中の panic がエラーになる
  Given Borrow が panic するページ型を 1 つ含むページ列がある
  When recognize_pages で処理する
  Then そのページは OronoError::Inference になり、他のページは処理される
```

## 受け入れ基準
- [x] `recognize_pages_with` の rustdoc に、`sink` が呼び出しスレッドで完了順に呼ばれることを追記する
- [x] `recognize_pages` / `PagesOptions::concurrency` の rustdoc に、事前に全画像を保持したコレクション（例: `Vec<DynamicImage>`）を渡した場合は concurrency がその保持量を減らさず、上限はこの呼び出しが同時に抱えるページ画像に適用されることを追記する
- [x] README の該当箇所も必要に応じて同期する
- [x] `src/pages.rs` の worker 側 `catch_unwind` を直接通す単体テストを追加する（例: `Borrow<DynamicImage>` が panic するページ型を含む入力で、そのページが `OronoError::Inference` になり他ページは成功する）
- [x] `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` / `cargo check --no-default-features` が通る

## テスト戦略（t_wadaスタイル）

### 単体（CI）
- panic する `Borrow` を持つページ型を `recognize_pages` に混ぜ、該当ページの結果が `OronoError::Inference`（`WORKER_PANIC_PREFIX` 付き）で、他のページが成功することを確認する。
- 既存の空入力・順序・エラー分離・`Break`・保持ページ数テストが通り続けることを確認する。

## 実装アプローチ
- **Red**: panic する `Borrow` のページ型を使うテストを追加する（実装がすでに捕捉していれば通ることを確認し、テストの対象分岐をカバーする）。
- **Green**: rustdoc と README を更新し、必要ならテストのアサーションを整える。
- **Refactor**: ドキュメントの表現を既存の `recognize_pages_with` の説明と重複しないよう整理する。

## 見積もり
1 ストーリーポイント

## 技術的考慮事項
- 依存関係: PBI-80（未マージのローカルブランチ `feat/pbi-80-recognize-pages-api`）。
- PBI-84（イテレータ panic の修正）と `src/pages.rs` のテストが近いが、この PBI はページ処理側の既存 `catch_unwind` 分岐と rustdoc が対象。着手順は PBI-84 の後ろでも前でもよいが、テストファイルの競合を避けるため PBI-84 の後にすると安全。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '55,110p' src/pages.rs
sed -n '130,145p' src/pages.rs
```

確認済み（2026-12-15）: `recognize_pages_with` の rustdoc には sink の呼び出しスレッドと順序の記述がなく、`PagesOptions::concurrency` には事前読み込みコレクションの注意がない。`src/pages.rs` の 133-142 行目に `recognize_shared` を囲む `catch_unwind` があるが、これを直接通すテストはない。

### 実装手順
1. panic する `Borrow` を持つ `TrackedPage` 風のテスト型を作り、`recognize_pages` の結果を検証するテストを追加する。
2. `recognize_pages` / `recognize_pages_with` / `PagesOptions` の rustdoc を更新する。
3. README の同時処理の節に、事前読み込みコレクションの注意が必要なら 1 文追記する。
4. 必須チェックを実行する。

### 落とし穴
- panic する `Borrow` は `recognize_shared` 呼び出しの引数評価中に起きるため、`catch_unwind` の内側で `page.borrow()` が呼ばれる構造になっていることを確認する（現在はクロージャ内で呼んでいる）。
- テスト中で panic を意図的に起こすと panic フックがテスト出力に表示される。既存の panic テストと同様、テスト自体は成功することを確認する。
- panic したページの index がどの結果に入るかをテストで固定する。

## Definition of Done
- [x] panic 経路のテストと既存テストが通り、必須チェックが通る
- [x] rustdoc と README の記述が実装と一致している
- [x] CI が通り main にマージされる
