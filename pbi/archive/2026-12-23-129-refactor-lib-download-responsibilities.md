# PBI: `lib.rs` から download 用ヘルパを戻し責務を整理する（refactor）

## ユーザーストーリー
保守担当者として、`download` feature 専用のエラー分類とフォールバック処理を download モジュールに置きたい。`lib.rs` は公開 API とエンジン構築に集中してほしい。

## 優先度
- 順位: 18 / 20（RICE 0.60）
- 根拠: 変更理由の分離。`holistic-code-improvement` 2026-12-23 ラウンド C8。

## BDD受け入れシナリオ

```gherkin
Scenario: キャッシュ回復の判定は download モジュールが持つ
  Given download feature 有効
  When 回復可能エラーを分類する
  Then 判定は download.rs の 1 実装を通る

Scenario: from_pretrained の挙動は変わらない
  Given 壊れたキャッシュ
  When from_pretrained を呼ぶ
  Then 回復可能な失敗だけ再取得し、それ以外は元のエラーを返す
```

## 受け入れ基準
- [x] `is_cache_recoverable_error` と `load_with_cache_fallback` を `download.rs` へ移す
- [x] `lib.rs` の `from_pretrained` は `download::load_with_cache_fallback` を呼ぶ
- [x] 既存の分類テストが新しいパスで通る
- [x] 公開 API は不変（`__download_test_support` は統合テストの公開経路として維持する）

## テスト戦略
- 回帰: `cargo test --features download --lib` のキャッシュ回復分類テスト。

## 見積もり
2 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオが確認される
- [x] `cargo fmt` / `cargo clippy --all-targets --features download -- -D warnings` / `cargo test --features download` が通る
- [x] 公開 API は不変
- [x] CHANGELOG 更新
