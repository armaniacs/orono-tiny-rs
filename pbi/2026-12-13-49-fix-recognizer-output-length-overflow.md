# PBI: recognizer 出力長の検証を checked 演算にする

## ユーザーストーリー
メンテナとして、バックエンドが異常な `steps` を返しても debug ビルドで panic せず `OronoError::UnexpectedOutputShape` を返してほしい、なぜなら `members.len() * steps * VOCAB_SIZE` は未検査で、fake や将来のバックエンドの異常値でプロセスを落とせるから。

## ビジネス価値
- 出力契約の検証が「異常値でも安全に Err」という契約を満たす。
- debug と release で挙動が変わらない。

## BDD受け入れシナリオ

```gherkin
Scenario: 巨大な steps は panic せず UnexpectedOutputShape
  Given steps=usize::MAX を返す fake backend
  When recognize_detected を呼ぶ
  Then OronoError::UnexpectedOutputShape が返る
  And panic しない

Scenario: 正常な出力は従来どおり
  Given steps=frames の fake backend
  Then 行数分の TextLine が返る
```

## 受け入れ基準
- [x] `members.len() * steps * VOCAB_SIZE` が checked 演算
- [x] overflow 時は `UnexpectedOutputShape { expected, actual }`
- [x] fake backend が巨大 steps を「確保せずに」返せる形になっている（`huge_steps`）
- [x] release でも同じテストが通る（`cargo test --release --lib ...`: 1 passed）

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 該当なし。

### 統合テスト
- fake backend で巨大 steps を返し、Err を確認。

### 単体テスト
- checked 演算のヘルパを切り出すなら境界値（0, 1, usize::MAX）。

## 実装アプローチ
- **Red**: `RecordingBackend` に「steps は巨大だが logits は空」を返すモードを追加（現状は `vec![-1.0; batch*steps*VOCAB]` を確保するので OOM する）。
- **Green**: checked_mul にして Err。

## 見積もり
1 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-40
- テスタビリティ: fake backend の logits 確保を steps から切り離す必要がある。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "let expected = members.len()" src/recognize/mod.rs
```

確認済み（2026-12-13）: `src/recognize/mod.rs:401` が unchecked。`RecordingBackend` は `vec![-1.0f32; batch * steps * VOCAB_SIZE]` を確保してから返すため、巨大 steps のテストには新しいモードが必要。

### 実装手順
```rust
let expected = members
    .len()
    .checked_mul(steps)
    .and_then(|v| v.checked_mul(VOCAB_SIZE))
    .ok_or_else(|| OronoError::UnexpectedOutputShape {
        expected: format!("[{}][{}][{}] (overflow)", members.len(), steps, VOCAB_SIZE),
        actual: format!("{} values", logits.len()),
    })?;
```

### 落とし穴
- テスト用 fake が先に OOM しないこと。
- `steps == 0` の既存チェックが先にあるので、0 はそちらで返る。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [ ] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
