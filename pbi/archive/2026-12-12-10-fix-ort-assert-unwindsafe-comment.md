# PBI: ort `catch_unwind(AssertUnwindSafe)` の rationale コメント追加

## ユーザーストーリー

メンテナーとして、`src/backend/ort.rs` の `catch_unwind(AssertUnwindSafe)` がなぜ安全なのかコードを読んだだけでわかるようにしたい。なぜなら、将来の修正で `AssertUnwindSafe` を誤って外したり、unwrap-safe でない操作を追加したりして panic 境界を壊すリスクを減らしたいから。

## ビジネス価値

- ORT バックエンド初期化の panic 安全性がドキュメント化され、回帰リスクが低下する
- セキュリティ観点で「panic がプロセスをクラッシュさせず `BackendInit` エラーに変換される」ことが明示される

## BDD 受け入れシナリオ

```gherkin
Scenario: AssertUnwindSafe の rationale がコメントで説明されている
  Given ソースコード `src/backend/ort.rs` の `from_bundle` 関数
  When  `catch_unwind(AssertUnwindSafe(...))` の呼び出し箇所を読む
  Then  `AssertUnwindSafe` を使用する理由（リソースリークや不整合状態が発生しない理由）を説明するコメントが存在する
```

```gherkin
Scenario: ORT 初期化パニックが BackendInit エラーに変換される
  Given 不正な ORT モデルバイト列または ORT_DYLIB_PATH が未設定
  When  `OrtBackend::from_bundle` を呼び出す
  Then  panic ではなく `OronoError::BackendInit` が返される
```

## 受け入れ基準

- [x] `src/backend/ort.rs` の `from_bundle` 内 `catch_unwind` 呼び出し直前に、`AssertUnwindSafe` が安全な理由を説明するコメント（英語）が追加されている
- [x] 既存テスト `from_bundle_rejects_garbage_bytes` がパスする
- [x] `cargo clippy --all-targets --features ort -- -D warnings` がクリーン

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- なし（コメント変更のみ）

### 統合テスト
- `tests/runtime_spike.rs` の `ort` 関連テスト（`#[ignore]`）が、ORT 環境でパスすることを確認

### 単体テスト
- `src/backend/ort.rs` 内の `from_bundle_rejects_garbage_bytes` がパスすること（panic 不変式の維持）

## 実装アプローチ

- **Outside-In**: コメント追加のみ。テストは既存の `from_bundle_rejects_garbage_bytes` で十分。
- **Red-Green-Refactor**: 変更前後でテストがグリーンであることを確認。

## 見積もり

1 ストーリーポイント（コメント追加のみ）

## 技術的考慮事項

- 依存関係: なし
- テスタビリティ: コードレビューでコメントの存在を確認
- 非機能要件: セキュリティ（panic 境界の明示化）

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "AssertUnwindSafe" src/backend/ort.rs
grep -n "catch_unwind" src/backend/ort.rs
```

既に rationale コメントが存在する場合は、この PBI は不要。

### 実装手順
1. `src/backend/ort.rs` の 54-57 行目付近、`catch_unwind(AssertUnwindSafe(|| { ... }))` の直前にコメントを挿入
2. コメント例（英語）:
   ```rust
   // AssertUnwindSafe is safe here because build_inner only constructs ORT
   // sessions and validates output names; it does not hold mutable references
   // to external state that could be left inconsistent by an unwind.
   let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
   ```
3. `cargo clippy --all-targets --features ort -- -D warnings` で確認

### 落とし穴
- `AssertUnwindSafe` は「このクロージャ内で unwind-safe な操作のみを行う」という保証を呼び出し側が宣言するもの。将来、クロージャ内で `MutexGuard` などの非 unwind-safe 型を保持するコードを追加しないこと。

## Definition of Done

- [x] rationale コメントが `src/backend/ort.rs` に追加されている
- [x] `cargo clippy --all-targets --features ort -- -D warnings` がクリーン
- [x] `cargo test --features ort` がクリーン（ORT 環境ありの場合）
- [x] コードレビュー完了（GitHub PR で approve）
