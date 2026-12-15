# PBI: plan cache 有効時の `run_recognizer` で推論中もロックを保持する

## ユーザーストーリー
`OronoConfig::plan_cache_capacity` を `Some(n)` にした利用者として、認識器の呼び出しが実際に内部 Mutex で直列化されてほしい。doc と実装が食い違い、将来の `&self` 経路で意図しない並行実行が起きるのを避けたいからだ。

## ビジネス価値
- 「`Some(n)` では従来どおり排他、容量 0 はロックなし」という PBI-76 の契約を内部バックエンド全体で一貫させる。
- 直列化の抜け道を残さず、将来の API 追加や最適化で再発しない構造にする。

## BDD受け入れシナリオ

```gherkin
Scenario: plan cache 有効時の単発認識は直列化される
  Given plan_cache_capacity が Some(4) の tract バックエンドがある
  When 複数スレッドが同時に run_recognizer を呼ぶ
  Then 同時に実行される推論は 1 つ以下になる

Scenario: 容量 0 の経路はロックを取らない
  Given plan_cache_capacity が 0 の tract バックエンドがある
  When 複数スレッドが同時に run_recognizer を呼ぶ
  Then ロック待ちなしで並行に実行できる
```

## 受け入れ基準
- [x] `TractBackend::run_recognizer` の `Some(plans)` 分岐で、`cached_recognizer_plan` だけでなく `run_recognizer_with_plans` の推論完了まで `MutexGuard` を保持する（`run_recognizer_batches` と同じ構造にする）
- [x] 容量 0（`plans` が `None`）の経路ではロックを取らないことを維持する
- [x] `Some(n)` で直列化されることをテストで示す。テスト用フック（同時実行数を数える仕組みなど）を追加するか、実モデルで計測する。難しい場合は理由と確認方法を PBI または PR に記録する
- [x] `src/lib.rs` の `recognize_shared` などの doc、`CHANGELOG.md`、README の説明と実装が一致している
- [x] `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` / `cargo check --no-default-features` が通る

## テスト戦略（t_wadaスタイル）

### 単体（CI）
- `plan_cache_is_absent_at_capacity_zero` を維持し、容量 0 で `plans` が `None` であることを固定する。
- `Some(n)` の直列化を観測できるテスト用フック、またはバックエンド内部の同時実行数を記録するテスト用カウンタで同時実行が 1 を超えないことを確認する。

### 実モデル（ignored）
- 必要に応じて、`plan_cache_capacity: Some(4)` の共有エンジンで複数スレッドから `recognize_shared` を同時に呼び、結果が直列と一致する既存テスト（`shared_engine_concurrent_pages_match_serial`）を再実行する。

## 実装アプローチ
- **Red**: 直列化の契約を固定するテスト（または同時実行を観測するテスト用フック）を追加する。
- **Green**: `run_recognizer` を `run_recognizer_batches` と同じ形にし、`Some` 分岐のロックを推論完了まで保持する。
- **Refactor**: ロック内で行う処理をヘルパーにまとめ、容量 0 のロックなし経路と対称な構造にする。

## 見積もり
2 ストーリーポイント

## 技術的考慮事項
- 依存関係: PBI-76（共有エンジン、未マージのローカルブランチ `feat/pbi-76-shared-engine-sync`）。
- 公開 API は変えない。`InferenceBackend` は内部トレイト。
- ロックを推論中に保持すると、`Some(n)` での同時ページ処理は意図どおり直列化される。容量 0 の性能には影響しない。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '440,485p' src/backend/tract.rs
```

確認済み（2026-12-15）: `run_recognizer` の 453-459 行目は `Some(plans)` の match アーム内で `lock_plans` の guard を取得しているが、アームを抜けた時点で drop される。その後 460 行目の `run_recognizer_with_plans` がロックなしで動く。`run_recognizer_batches` の 478-485 行目は guard を推論完了まで保持している。

### 実装手順
1. Red: `Some(n)` で `run_recognizer` の推論が直列化されることをテストで表現する（現行では並行実行できてしまうことを確認する）。
2. Green: `run_recognizer` を、無効な入力と容量 0 を先に処理し、`Some` のときは guard を持ったまま `run_recognizer_with_plans` まで実行する構造にする。
3. 容量 0 のロックなし経路と既存の plan cache テスト（ignored を含む）を確認する。
4. 必須チェックを実行する。

### 落とし穴
- `run_recognizer` の中には「入力検証が失敗したらプランを作らずにエラーを返す」経路と「容量 0 はロックを取らない」経路がある。ガードで分岐を分け、無効入力や容量 0 で不要なロックを取らないようにする。
- guard を `run_recognizer_with_plans` に渡すと借用が複雑になる場合は、`Some` 分岐の中で `let result = ...; result` の形にしてアーム全体をロック区間にする。
- テスト用フックは `#[cfg(test)]` に閉じ込め、リリースビルドのホットパスにカウンタを残さない。

## Definition of Done
- [x] 直列化のテストと既存テストが通り、必須チェックが通る
- [x] doc と CHANGELOG の説明が実装と一致している
- [x] CI が通り main にマージされる
