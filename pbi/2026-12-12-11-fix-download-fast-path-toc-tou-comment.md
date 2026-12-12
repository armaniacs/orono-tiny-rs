# PBI: download 高速パスの TOCTOU 時間窓をコメントまたは再チェックで明記

## ユーザーストーリー

セキュリティ担当者として、`src/download.rs` の `ensure_assets_from_base_url` の高速パス（キャッシュヒット判定）とダウンロード処理の間に TOCTOU 時間窓があることを把握したい。なぜなら、複数プロセスが同じキャッシュディレクトリを共有する場合に、ファイルが判定後に置き換えられる可能性を許容範囲として明示し、必要に応じて再チェックを入れたいから。

## ビジネス価値

- キャッシュ検証の競合状態に関するセキュリティ上の不透明性が解消される
- SHA-256 検証後にアトミックリネームを行うため実害は限定的だが、設計意図がドキュメント化される

## BDD 受け入れシナリオ

```gherkin
Scenario: 高速パスのキャッシュヒット判定がコメントで説明されている
  Given `src/download.rs` の `ensure_assets_from_base_url`
  When  すべてのアセットがキャッシュ済みかつ SHA-256 一致のケースを読む
  Then  高速パスが「ゼロネットワーク I/O」であること、および TOCTOU 時間窓が許容範囲である理由（SHA-256 検証＋アトミックリネームにより致命的ではない）を説明するコメントが存在する
```

```gherkin
Scenario: キャッシュヒット後も各アセットの整合性が個別にチェックされる
  Given キャッシュディレクトリに一部ファイルのみ存在する状態
  When `ensure_assets_from_base_url` を呼び出す
  Then 存在しないファイルまたは SHA-256 不一致のファイルのみが再ダウンロード対象となる
```

## 受け入れ基準

- [ ] `src/download.rs` の `ensure_assets_from_base_url` 高速パス（178-183 行目付近）に、TOCTOU 時間窓とその許容理由を説明するコメント（英語）が追加されている
- [ ] 既存テスト `bdd_initial_download_follows_302_verifies_sha256_and_reuses_cache_offline` がパスする
- [ ] `cargo clippy --all-targets --features download -- -D warnings` がクリーン

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- なし（コメント変更のみ）

### 統合テスト
- `tests/download_flow.rs` の全テストがパスすること（モック HTTP サーバーによる決定的テスト）

### 単体テスト
- `src/download.rs` 内の `temp_part_path_stays_in_same_cache_dir_and_is_unique` がパスすること

## 実装アプローチ

- **Outside-In**: コメント追加のみ。既存の `download_flow.rs` 統合テストで挙動を検証。
- **Red-Green-Refactor**: 変更前後でテストがグリーンであることを確認。

## 見積もり

1 ストーリーポイント（コメント追加のみ）

## 技術的考慮事項

- 依存関係: なし
- テスタビリティ: コードレビューでコメントの存在を確認
- 非機能要件: セキュリティ（TOCTOU 時間窓の明示）

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "Fast path" src/download.rs
grep -n "cached_file_valid" src/download.rs
```

既に TOCTOU に関するコメントが存在する場合は、この PBI は不要。

### 実装手順
1. `src/download.rs` の 177-183 行目付近、高速パスの `if assets.iter().all(...)` ブロック直後にコメントを挿入
2. コメント例（英語）:
   ```rust
   // Fast path: if every asset is already cached and matches SHA-256, skip network I/O.
   // There is a TOCTOU window between this check and the per-file download below, but
   // it is benign: each file is re-verified by SHA-256 before the atomic rename, so a
   // replaced or corrupted file simply triggers a re-download rather than a silent failure.
   ```
3. `cargo clippy --all-targets --features download -- -D warnings` で確認

### 落とし穴
- 高速パスを「完全に競合状態がない」と主張しないこと。SHA-256 検証後のアトミックリネームで保護されていることを正確に記述する。

## Definition of Done

- [ ] TOCTOU に関するコメントが `src/download.rs` に追加されている
- [ ] `cargo clippy --all-targets --features download -- -D warnings` がクリーン
- [ ] `cargo test --features download` がクリーン
- [ ] コードレビュー完了（GitHub PR で approve）
