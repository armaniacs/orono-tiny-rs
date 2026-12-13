# PBI: plan cache 容量テストのコメントを LRU 後の事実に合わせる

## ユーザーストーリー
メンテナとして、`plan_cache_capacity_covers_a_mixed_orientation_page` のコメントが現在の eviction 方針を正しく説明してほしい、なぜなら LRU 化後も「FIFO thrashes above capacity」と書かれており、LRU なら崖を避けられると誤読するから。

## ビジネス価値
- テストの意図（容量が作業集合を覆うことの固定）が正しく読める。
- 「ポリシーではなく容量が本質」という ADR 0002 の結論とコメントが一致する。

## BDD受け入れシナリオ

```gherkin
Scenario: コメントが LRU でも崖は残ることを説明する
  Given src/backend/tract.rs の容量テスト
  When コメントを読む
  Then FIFO 固有の説明ではなく「LRU でも容量超過の循環スキャンは全 miss」と書かれている
```

## 受け入れ基準
- [x] コメントが LRU 前提の説明になっている
- [x] `MAX_PLAN_CACHE_ENTRIES >= 32` の意図（ADR 0002 の測定に基づく）が保たれている
- [x] `cargo test --lib backend::tract::tests::plan_cache` が通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 該当なし。

### 統合テスト
- 該当なし。

### 単体テスト
- 既存の const assert と `cyclic_scan_over_more_keys_than_capacity_misses_every_revisit_even_with_lru` が根拠。

## 実装アプローチ
- コメント修正のみ（コード変更なし）。

## 見積もり
1 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-42（容量 32）、PBI-45（LRU）

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '720,730p' src/backend/tract.rs
```

確認済み（2026-12-14）: `src/backend/tract.rs:726` に「FIFO thrashes above capacity」とある。

### 実装手順
1. コメントを「容量が作業集合を覆わないと、LRU でも 2 周目は全 miss（cyclic scan の単体テスト参照）」に置き換える。

### 落とし穴
- 容量の根拠となる数値（32）は ADR 0002 が正。コメントに新しい未測定値を書かない。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
