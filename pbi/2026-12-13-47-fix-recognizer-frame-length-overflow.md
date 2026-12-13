# PBI: 認識器入力長の検証を checked 演算にする

## ユーザーストーリー
メンテナとして、`validate_recognizer_input` が任意の `frames` に対しても panic せず一貫した `Err` を返してほしい、なぜなら debug ビルドでは `frames * KIBINAGO_FRAME_WIDTH` が overflow panic し、release ビルドでは wrap によって不正な入力が `Ok` になり得るから。

## ビジネス価値
- backend 共通バリデータが「どんな数値でも安全」という契約を実際に満たす。
- overflow ケースをテスト表に足すことで、将来の呼び出し元追加時にも退行しない。

## BDD受け入れシナリオ

```gherkin
Scenario: 巨大な frames は panic せず Err になる
  Given batch=1, frames=usize::MAX, input_len=0
  When validate_recognizer_input を呼ぶ
  Then debug でも release でも OronoError::Inference が返る

Scenario: 既存の正当な入力は変わらない
  Given batch=2, frames=3, input_len=2*3*16*64
  When validate_recognizer_input を呼ぶ
  Then Ok(3*16) が返る
```

## 受け入れ基準
- [x] `frames * KIBINAGO_FRAME_WIDTH` が `checked_mul` になり、overflow は `OronoError::Inference`
- [x] テスト表に `(1, usize::MAX, 0)` と `(usize::MAX, usize::MAX, 0)` を追加
- [x] `cargo test` と `cargo test --release` の両方で同じ結果（release: 1 passed, 0 failed）
- [x] `batch == 0` / `frames == 0` の既存エラーメッセージは維持

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 該当なし（内部バリデータ）。

### 統合テスト
- tract バックエンドの `run_recognizer` に不正 frames を渡すと Err になること（テスト用 seam 経由）。

### 単体テスト
- 既存の `validate_recognizer_input_enforces_one_contract` のテーブル拡張。
- debug/release で差が出ないことを CI の両プロファイルで確認。

## 実装アプローチ
- **Red**: テスト表に overflow ケースを追加（debug で panic することを確認）。
- **Green**: `checked_mul` に変更。
- **Refactor**: エラーメッセージを既存の形式に統一。

## 見積もり
1 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-40（バリデータ一本化）
- テスタビリティ: 純関数なので単体で完結。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '100,130p' src/backend/mod.rs
```

確認済み（2026-12-13）: `src/backend/mod.rs:118` が `let length = frames * KIBINAGO_FRAME_WIDTH;`。直後の `expected` は checked 済み。テスト表には batch 側の overflow のみがある。

### 実装手順
```rust
let length = frames
    .checked_mul(KIBINAGO_FRAME_WIDTH)
    .ok_or_else(|| OronoError::Inference("recognizer frame length overflows".to_string()))?;
```

### 落とし穴
- `#[should_panic]` ではなく、Err を返すテストとして書く（release でも同じ期待値にする）。
- `(usize::MAX, usize::MAX, 0)` は `length` の overflow で先に Err になること。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [ ] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
