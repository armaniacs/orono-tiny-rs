# PBI: 並列 worker の panic→エラー変換を共通ヘルパへ集約する

## ユーザーストーリー
メンテナとして、worker やバックエンドの panic を `OronoError::Inference` に変換する処理を 1 箇所にまとめたい。現在同じ `catch_unwind` + `panic_message` + 文字列整形が複数箇所にコピーされ、`InferenceBackend` と `ExclusiveInferenceBackend` の既定 `run_recognizer_batches` も丸ごと重複しているため、新しい並列処理やバックエンドを追加するたびに定型コードと文言が増えていくからだ。

## ビジネス価値
- panic 変換の重複を削減し、新しい並列処理を追加するときの実装量と文言ドリフトを減らす。
- 既存のエラーメッセージ（接頭辞を含む）と挙動をテストで固定したまま内部構造を整理できる。
- 将来 `PBI-95` でエラー型を構造化する際の変更点を 1 箇所に集約できる。

## 優先度
- 順位: 2 / 10
- RICEスコア: 1.80（Reach=2 / Impact=1 / Confidence=90% / Effort=1 SP）
- 根拠: 1 SP で完了でき、既存テストが文言を固定しているため退行リスクが低い Quick Win。backend と pages の変更が 1 箇所に集まる。

## BDD受け入れシナリオ

```gherkin
Scenario: どの panic 変換経路でも従来と同じエラーになる
  Given 検出器・認識 worker・ページ処理・モデルロードの各経路で panic を発生させる入力がある
  When それぞれの処理を実行する
  Then 従来と同じ種別・接頭辞・panic メッセージを含む OronoError が返る

Scenario: 認識バッチの既定実行が共通実装で動く
  Given 共有バッチ実行関数と、それを呼ぶバックエンド実装がある
  When 複数リクエストを順に実行し、途中で 1 つが panic する
  Then 成功リクエストの結果は入力順で返り、panic したリクエストだけがエラーになる
```

## 受け入れ基準
- [x] `src/parallel.rs` の `panic_message` と panic→エラー変換ヘルパ（例: `worker_panic` の公開化と `catch_with` / `catch_worker`）を `pub(crate)` で共有できるようにする（`panic_message` / `labelled_panic_message` / `worker_panic` / `catch_with` / `catch_worker` を `pub(crate)` 化）
- [x] `src/backend/mod.rs` の `run_detector_guarded`、`InferenceBackend::run_recognizer_batches` 既定実装、`ExclusiveInferenceBackend::run_recognizer_batches` 既定実装を共通ヘルパ経由に置き換える（`catch_with` / `catch_worker` と共有 `run_recognizer_batches_serial` を使用）
- [x] `src/pages.rs:213-232` のページ取得 panic とページ処理 panic のインライン変換を共通ヘルパへ置き換える（`worker_panic` と `catch_worker` を使用し、`PagePull::Panic` の index と停止挙動を維持）
- [x] `src/backend/tract.rs:595-603` のモデルロード panic 変換を共通ヘルパ（または `panic_message` 共有）へ揃える（`labelled_panic_message` を使用し `BackendInit` を維持）
- [x] `InferenceBackend` と `ExclusiveInferenceBackend` の `run_recognizer_batches` の重複本体を 1 つの共有関数（例: `run_recognizer_batches_serial`）に統合する（`src/backend/mod.rs` の自由関数へ統合）
- [x] 既存のエラーメッセージ（`parallel worker panicked: ...`, `detector panicked: ...`, `model loading thread panicked: ...`）と `BackendInit` / `Inference` の種別を変えない（既存テストを変更せず全パス）
- [x] 公開 API は変更しない（変更は `pub(crate)` 内部のみ）
- [x] `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` / `cargo check --no-default-features` が通る（実装後に全コマンド成功を確認）

## テスト戦略（t_wadaスタイル）

### 単体テスト（CI）
- `src/parallel.rs` の既存 `panic_message_handles_str_string_and_opaque_payloads`、`map_ordered_*`、`for_each_chunk_mut_*` を維持し、新しい共通ヘルパに対しても文字列 panic・`String` panic・非文字列 payload を確認する。
- `src/backend/mod.rs` の `detector_panic_becomes_err_with_payload` と `default_batch_runner_keeps_recognizer_panic_payload` を維持し、両 trait の既定実装が共通関数を通ることを確認する。
- `src/pages.rs` の `panicking_borrow_becomes_page_error_without_stopping_others` と `iterator_panic_becomes_page_error_and_stops_supply` を維持する。
- `src/backend/tract.rs:1890` 付近の `load_models_turns_a_panicking_loader_into_a_backend_error` を維持し、`BackendInit` と元メッセージが変わらないことを確認する。

### 構造確認
- 共有化後、`panic_message` と `WORKER_PANIC_PREFIX` を参照する整形コードが共通ヘルパ以外に残っていないことを `grep` で確認する（テスト内の期待値リテラルを除く）。

## 実装アプローチ
- **Red**: 既存テストが通っている状態を確認し、共通ヘルパを直接テストする単体テスト（非文字列 payload を含む）を追加する。
- **Green**: `parallel.rs` に `catch_worker` 系ヘルパを追加し、`backend/mod.rs` の 3 箇所と `pages.rs` の 2 箇所を置き換える。`ExclusiveInferenceBackend` の既定実装は共有の自由関数へ移す。
- **Refactor**: 不要になったインライン `format!` と `catch_unwind` を削除し、`tract.rs` のローダー panic も `panic_message` 共有で揃える。

## 見積もり
1 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。
- 接頭辞は経路ごとに異なる（`WORKER_PANIC_PREFIX` = `parallel worker panicked`、検出器は `detector panicked`、ローダーは `model loading thread panicked`）。挙動維持のため、ヘルパはラベルまたはエラー生成クロージャを受け取れる形にする。
- `src/backend/ort.rs:60-70` の初期化全体を包む `catch_unwind` は「panic のメッセージを捨てて `BackendInit` を返す」専用の別契約なので、この PBI では触らない。
- `AssertUnwindSafe` の安全性コメントは移動先で維持する（既存の意図: 呼び出し側が Err を受けて状態を破棄する）。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "catch_unwind\|WORKER_PANIC_PREFIX\|panic_message\|worker_panic" src/parallel.rs src/backend/mod.rs src/pages.rs src/backend/tract.rs
grep -n "fn run_recognizer_batches" -A28 src/backend/mod.rs
```

確認済み（2026-12-15）: 以下は未整理で重複が存在する。
- `src/parallel.rs:9-24` に `WORKER_PANIC_PREFIX`, `panic_message`, private な `worker_panic`。
- `src/backend/mod.rs:274-300` と `324-348` に `run_recognizer_batches` の既定実装が完全に重複（両方とも同じ `catch_unwind` と `format!("{WORKER_PANIC_PREFIX}: ...")`）。
- `src/backend/mod.rs:146-162` に `run_detector_guarded` の `catch_unwind` と `detector panicked:` 整形。
- `src/pages.rs:213-221`（ページ取得 panic）と `223-232`（ページ処理 panic）にインライン整形が 2 箇所。
- `src/backend/tract.rs:595-603` に `loader_result` の `model loading thread panicked:` 整形。
- `src/backend/ort.rs:60-70` と `437` 付近の `catch_unwind` は ort 固有の別契約・テスト用で、今回の対象外。

### 実装手順
1. `src/parallel.rs` に汎用ヘルパを追加する。例:
   ```rust
   pub(crate) fn catch_with<T>(
       label: &str,
       f: impl FnOnce() -> T,
   ) -> Result<T, OronoError> {
       std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
           .map_err(|payload| OronoError::Inference(format!("{label}: {}", panic_message(payload.as_ref()))))
   }
   ```
   ただし既存の `worker_panic` が返すエラー型・文言と完全一致することを確認する。
2. `backend/mod.rs` の `run_detector_guarded` と 2 つの `run_recognizer_batches` 既定実装を共通ヘルパ＋共有自由関数に置き換える。
3. `pages.rs` の 2 箇所のインライン整形を置き換える（`Iterator` panic と `recognize_shared` panic）。
4. `tract.rs` の `loader_result` は `panic_message` を使い続けつつ、`catch_unwind` と整形がヘルパで表現できるなら揃える。
5. 既存テストと `grep` で重複が消えたことを確認する。

### 落とし穴
- 既存テストはエラー文字列を完全一致または部分一致で検証している（`src/backend/mod.rs:506`, `src/parallel.rs:234`, `src/pages.rs:374` など）。文言を変えずに移行する。
- `ExclusiveInferenceBackend` は `&mut self` のメソッドを持つため、共有自由関数へ移す際は `FnMut` クロージャを受け取る形にする。
- `catch_unwind` は `UnwindSafe` ではない内部可変状態を扱うため、既存箇所の `AssertUnwindSafe` の理由コメントを消さない。
- ページ取得の `PageSource::next_page` は `Mutex` 内のイテレータを呼ぶため、ロック中に panic すると poisoned 状態になる。既存の `PoisonError::into_inner` 方針を維持する。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとしてパスする（`detector_panic_becomes_err_with_payload`, `default_batch_runner_keeps_recognizer_panic_payload`, `serial_batch_runner_preserves_order_and_isolates_panic`, `panicking_borrow_becomes_page_error_without_stopping_others`, `iterator_panic_becomes_page_error_and_stops_supply`, `load_models_turns_a_panicking_loader_into_a_backend_error`, 共通ヘルパの payload 別テストがパス）
- [x] `run_recognizer_batches` を含む worker panic 変換の重複が共通ヘルパに集約されている（`grep` で共通ヘルパ・テストの期待値以外に整形コードなし）
- [x] 既存のエラー種別・文言が変わっていない（`parallel worker panicked: ...` / `detector panicked: ...` / `model loading thread panicked: ...` と `Inference` / `BackendInit` を維持）
- [x] 必須チェックが通る（fmt / clippy / test / `--no-default-features` check すべて成功）
- [x] コードレビュー完了
- [x] リファクタリング完了
