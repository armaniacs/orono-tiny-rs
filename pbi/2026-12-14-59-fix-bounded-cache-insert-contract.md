# PBI: BoundedCache::insert の「既存キーは値を更新しない」契約を明示する

## ユーザーストーリー
メンテナとして、`BoundedCache::insert` が既存キーの値を更新しないことを型かテストで保証してほしい、なぜなら現在はコメントだけが根拠で、将来の呼び出し元が「insert は上書きする」と誤解すると古い plan を返し続けるから。

## ビジネス価値
- 「miss 後のみ insert する」という呼び出し契約がコードで固定される。
- plan cache が古い値で汚染される事故を未然に防ぐ。

## BDD受け入れシナリオ

```gherkin
Scenario: 既存キーへの insert は値を変えない
  Given key=1 に 10 が入っている
  When insert(1, 99) する
  Then get(1) は 10 のままである
  And recency は更新される

Scenario: miss 後の insert は新規に追加される
  Given 空の cache
  When insert(1, 10) する
  Then get(1) は 10 である

Scenario: 契約違反を debug で検出する（採用時）
  Given key=1 が存在する
  When debug ビルドで insert(1, 99) する
  Then debug_assert により契約違反が報告される
```

## 受け入れ基準
- [ ] 既存キー insert の意味（値は保持・recency のみ更新）がメソッド名または doc で明確
- [ ] 既存キーの値が変わらないことをテストで固定
- [ ] （任意）`debug_assert!(!self.map.contains_key(&key), ...)` を足す場合は `#[cfg(debug_assertions)] #[should_panic]` テストを追加
- [ ] `plan_cache_evicts_the_least_recently_used` が通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 該当なし。

### 統合テスト
- 該当なし（plan cache の挙動は tract の単体テストで確認済み）。

### 単体テスト
- 既存キー insert で値が変わらず recency だけ上がること。
- debug_assert を採用する場合の should_panic（`cfg(debug_assertions)`）。

## 実装アプローチ
- **Red**: 既存キー insert 後に古い値が返ることを明示するテスト（現状でも通る特性テスト）。
- **Green**: 採用するなら `debug_assert` を追加し、メソッド名を `insert_if_absent` に変えるか doc を強化。
- **Refactor**: 呼び出し元 `concretized_plan` は `get` が None のときだけ insert していることをコメントで保証。

## 見積もり
1 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-45（LRU 化）
- テスタビリティ: `BoundedCache` は private なので単体テストで完結。
- 非機能要件: なし。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "fn insert" src/backend/tract.rs
```

確認済み（2026-12-14）: `BoundedCache::insert` は既存キーのとき `touch` して即 return し、値を更新しない。

### 実装手順
1. 既存キー insert の特性テストを追加。
2. doc を「既存キーでは値ではなく recency のみ更新する。呼び出し元は miss 後にのみ insert すること」に明確化。
3. debug_assert を採用する場合は cfg 付き should_panic テストを追加。

### 落とし穴
- `debug_assert` を入れると、将来「上書きしたい」呼び出し元が debug で panic する。意図的な契約として CHANGELOG/PBI に残す。
- `#[should_panic]` テストは `cfg(debug_assertions)` を付けないと release で落ちる。

## Definition of Done
- [ ] 全 BDD シナリオが自動テストとして実装されパスする
- [ ] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [ ] コードレビュー完了
- [ ] リファクタリング完了（グリーン後）
- [ ] ドキュメント更新済み
