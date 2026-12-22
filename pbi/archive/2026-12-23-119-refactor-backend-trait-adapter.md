# PBI: 共有/排他バックエンド trait のアダプタを generics に統合する（refactor）

## ユーザーストーリー
保守担当者として、`InferenceBackend` と `ExclusiveInferenceBackend` の橋渡しが手書きの転送実装になっていてほしいくない。メソッドを 1 つ増やすたびに trait 2 つとアダプタを同時に直す必要がある。

## 優先度
- 順位: 19 / 20（RICE 0.48）
- 根拠: 拡張性の改善だが効果は将来の変更時。`holistic-code-improvement` 2026-12-23 ラウンド C10。

## BDD受け入れシナリオ

```gherkin
Scenario: 排他バックエンドは generic アダプタで共有 API になる
  Given ExclusiveInferenceBackend を実装したバックエンド
  When SerializedBackend で包む
  Then 共有 InferenceBackend として使え、並列ページ非対応を報告する

Scenario: ロックは 1 回のバッチ呼び出し全体で保持される
  Given 排他バックエンド
  When run_recognizer_batches を呼ぶ
  Then 内部のバッチ実行中に他の呼び出しが割り込まない
```

## 受け入れ基準
- [x] `SerializedBackend<B: ExclusiveInferenceBackend>` を generic にし、`Box<dyn ...>` を廃止する
- [x] `Mutex` のポイズン回復方針（`PoisonError::into_inner`）を維持する
- [x] `supports_parallel_pages() = false` と `recognizer_parallelism` の転送を維持する
- [x] 既存の ort バックエンドテスト（`serialized_backend_does_not_support_parallel_pages` 等）が通る
- [x] 公開 API は不変

## テスト戦略
- 単体（backend/mod）: NoopExclusiveBackend で共有 API の振る舞いを固定する。
- 回帰: `--features ort` の check/clippy と既存テスト。

## 見積もり
5 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオがテストで確認される
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API は不変
- [x] CHANGELOG 更新
