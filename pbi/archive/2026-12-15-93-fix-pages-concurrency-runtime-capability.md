# PBI: ページ並列化の可否をビルド feature ではなく実行時バックエンド能力で判定する

## ユーザーストーリー
`ort` feature を有効にしたビルドで `RuntimeKind::Tract` を使うライブラリ利用者として、`recognize_pages` を並列実行してほしい。現在 `src/pages.rs` が `cfg!(feature = "ort")` を見て concurrency を常に 1 に固定するため、実行時に tract を選んでいても、tract 自体は並列実行できるのにページ処理が直列化されるからだ。

## ビジネス価値
- `tract` と `ort` を両方有効にしたビルド（例: CLI やアプリが実行時にランタイムを選ぶ構成、`--features ort` を付けた既定ビルド）で、tract 利用者の `recognize_pages` が意図した並列性能を取り戻す。
- ページ並列化の可否を、コンパイル時 feature ではなく実際に使うバックエンドの能力として表現し、バックエンド追加時の判定漏れを防ぐ。
- `ort` バックエンドの直列化保証（`SerializedBackend` による共有排他）は維持する。

## 優先度
- 順位: 1 / 10
- RICEスコア: 3.40（Reach=4 / Impact=2 / Confidence=85% / Effort=2 SP）
- 根拠: 既定 feature の tract は常に有効で、任意の `ort` を足すだけで `RuntimeKind::Tract` のページ並列が失われる実害のある挙動。修正範囲は内部 trait と `pages.rs` に閉じ、モックで機能組み合わせをテストできる。

## BDD受け入れシナリオ

```gherkin
Scenario: tract と ort の両 feature が有効でも tract はページ並列で動く
  Given tract と ort の feature が有効なビルドで、ランタイムを Tract に設定したエンジンがある
  When 複数ページを concurrency 2 以上で recognize_pages に渡す
  Then 2 ページ以上が同時に処理され、結果は入力順で返る

Scenario: ort バックエンドは従来どおり直列に処理する
  Given ort バックエンドで構築されたエンジンがある
  When 複数ページを concurrency 2 以上で recognize_pages に渡す
  Then 推論は 1 ページずつ直列化され、結果は入力順で返る

Scenario: 1 ページの失敗は他のページを止めない
  Given サイズ超過のページを含む複数ページがある
  When concurrency 2 で recognize_pages を実行する
  Then 該当ページだけが Err になり、残りのページは処理される
```

## 受け入れ基準
- [x] `InferenceBackend` にページを並行処理できるかを返す能力メソッド（例: `supports_parallel_pages(&self) -> bool`、内部 trait の既定実装は `true`）を追加するか、同等のバックエンド能力を `OronoOcr` から取得できるようにする
- [x] `SerializedBackend`（`ort` を包む排他ラッパー）は能力を `false` と返し、`tract` とテスト用モックは `true` を返す
- [x] `src/pages.rs` の `cfg!(feature = "ort")` 分岐を削除し、`recognize_pages_with` が実行時バックエンドの能力に応じて `effective_page_concurrency` を使うか 1 にする
- [x] `PagesOptions` / `recognize_pages` / `recognize_pages_with` の rustdoc と `README.md` の「`ort` feature を有効にしたビルドでは常に 1 ページずつ」という記述を、バックエンド能力に基づく説明へ更新する
- [x] `cargo test` と `cargo test --features ort --lib pages::`（モックのみで ORT ライブラリ不要）および `cargo check --features ort` が通る
- [x] 公開 API の型・シグネチャは変えない（`InferenceBackend` は crate 非公開）

## テスト戦略（t_wadaスタイル）

### 単体テスト（ページ並列・モック）
- 並行実行を観測できるテスト用バックエンド（同時実行中カウンタまたは待ち合わせバリア）を使って、`PagesOptions { concurrency: 2 }` で複数ページが同時に処理されることを確認する。`cfg!(feature = "ort")` が残っていれば `cargo test --features ort --lib pages::` で失敗する（Red）。
- `SerializedBackend` に包んだテスト用排他バックエンドで `supports_parallel_pages()` が `false` を返すことを確認する。
- 既存の `results_preserve_input_order_and_match_serial`, `oversized_page_fails_without_stopping_the_others`, `break_stops_new_pages_and_waits_for_in_flight_ones`, `held_images_never_exceed_concurrency` を機能組み合わせごとに実行する。

### 統合・コンパイル確認
- 既定 feature、`--features ort`（`tract` + `ort`）、`--no-default-features` でページ関連モジュールをコンパイルし、警告ゼロを確認する。
- `ort` バックエンドの実体を使う並列化不可の確認は既存の `SerializedBackend` 契約テストと `cargo check --features ort` で担保する（`ORT_DYLIB_PATH` がない環境でも実行できるよう、ランタイム初期化なしのテストにする）。

## 実装アプローチ
- **Red**: モックバックエンドで 2 ページが同時に走ることを観測するテストを `src/pages.rs` に追加し、`cargo test --features ort --lib pages::` で失敗することを確認する。
- **Green**: `InferenceBackend` に能力メソッドを追加し、`SerializedBackend` で `false`、`pages.rs` で能力参照に変更する。
- **Refactor**: `cfg!(feature = "ort")` の分岐と関連コメントを整理し、rustdoc と README を更新する。

## 見積もり
2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。
- **挙動変更を含む**: これまで `ort` feature 有効時は tract でも `recognize_pages` が直列だった。両 feature 有効時の tract は並列になる。README:93 と `PagesOptions::concurrency` の doc を同時に更新し、CHANGELOG に明記する。
- `OrtBackend` は `SerializedBackend` に包まれて構築される（`src/backend/mod.rs:214-221`, `351-401`）。能力の `false` はこのラッパーが持つ。
- `InferenceBackend` は `pub(crate)` の内部 trait。テスト用モックは既定実装 `true` のままで既存テストが動く。`ExclusiveInferenceBackend` 側に能力を追加する必要はないが、`SerializedBackend` が委譲しないよう明示的に `false` を返す。
- feature が `ort` のみで `tract` 無効のビルドでは `RuntimeKind::default()` は `Ort` になる（`src/types.rs:84-95`）。その場合は従来どおり `SerializedBackend` が直列化する。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n 'cfg!(feature = "ort")\|effective_page_concurrency\|DEFAULT_PAGE_CONCURRENCY' src/pages.rs
grep -n 'struct SerializedBackend\|impl InferenceBackend for SerializedBackend\|fn recognizer_parallelism' src/backend/mod.rs
grep -n 'ort.*feature\|1 ページずつ' README.md src/pages.rs
```

確認済み（2026-12-15）: `src/pages.rs:192-198` に `let concurrency = if cfg!(feature = "ort") { 1 } else { ... effective_page_concurrency(...) }` がある。`src/backend/mod.rs:351-401` に `SerializedBackend` があり `InferenceBackend` を実装している。`README.md:93` と `PagesOptions` の rustdoc（`src/pages.rs:96-111`）に「`ort` feature を有効にしたビルドでは `concurrency` に関係なく 1 ページずつ」と明記されている。`InferenceBackend` にページ並列可否の能力メソッドは未実装。

### 実装手順
1. `src/backend/mod.rs` の `InferenceBackend` に `fn supports_parallel_pages(&self) -> bool { true }` を追加する（名前は既存の `recognizer_parallelism` に合わせてもよい）。
2. `impl InferenceBackend for SerializedBackend` に `false` を返す実装を足す。
3. `src/pages.rs:192-198` を `self.backend.supports_parallel_pages()` による分岐に変更する。`cfg!(feature = "ort")` を削除する。
4. モックで同時実行を観測するテストと `SerializedBackend` 能力テストを追加し、`cargo test --features ort --lib pages::` で確認する。
5. `PagesOptions` / `recognize_pages` / `recognize_pages_with` の rustdoc、`README.md:93`、CHANGELOG を更新する。

### 落とし穴
- テスト用の `SerializedBackend` 構築には `ExclusiveInferenceBackend` モックが必要。ORT ランタイムを初期化しないよう、`OrtBackend` を作らずモックだけでテストする。
- 同時実行のテストをバリア待ちにすると、修正前は concurrency 1 で永久に待ってハングする。タイムアウト付きのチャネルや、同時実行数を記録する方式にしてテスト失敗として検出できるようにする。
- 既存の `DEFAULT_PAGE_CONCURRENCY` や `effective_page_concurrency` の境界テストは変えない。`cfg!` を消したことで `use` が未使用にならないか確認する。
- `--features ort` は既定 feature の `tract` を残すため、両 feature 有効のテストがこのビルドに当たる。CI に `cargo test --features ort --lib pages::` を追加するか、ローカル必須チェックに含める。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとしてパスする
- [x] 両 feature 有効ビルドで tract のページ並列が観測できる
- [x] `ort` バックエンドの直列化が維持されている
- [x] rustdoc・README・CHANGELOG が更新されている
- [x] 必須チェックと `cargo check --features ort` が通る
- [x] コードレビュー完了
