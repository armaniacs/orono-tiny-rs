# PBI: letterbox 入力 oversize 時の白パディング挙動をコメントで明記

## ユーザーストーリー

メンテナーとして、`src/detect/letterbox.rs` の `build_detector_inputs` で、リサイズ後の `nh`/`nw` が `size`（1024）を超える場合に白パディングが残る挙動をコードを読んだだけでわかるようにしたい。なぜなら、`nh.min(size)` / `nw.min(size)` による制限が単なる安全策なのか仕様なのかが不明瞭で、将来の誤修正を防ぎたいから。

## ビジネス価値

- レターボックス前処理のエッジケース動作がドキュメント化され、保守性が向上する
- 入力画像が 1024px を超える場合の処理結果が明示される

## BDD 受け入れシナリオ

```gherkin
Scenario: oversize 入力時の白パディング挙動がコメントで説明されている
  Given `src/detect/letterbox.rs` の `build_detector_inputs` 関数、212-213 行目付近
  When `nh.min(size)` / `nw.min(size)` を読む
  Then リサイズ結果がキャンバスサイズを超える場合、超過分は白パディング（正規化済み白）のまま残ることを説明するコメントが存在する
```

```gherkin
Scenario: 正常サイズ入力ではレターボックスが完全に適用される
  Given 入力画像の `nh <= size` かつ `nw <= size`
  When `build_detector_inputs` を呼び出す
  Then リサイズ済み画像がキャンバス左上に配置され、残りは白パディングとなる
```

## 受け入れ基準

- [x] `src/detect/letterbox.rs` の `build_detector_inputs` 内、`nh.min(size)` / `nw.min(size)` のループに、oversize 時の白パディング挙動を説明するコメント（英語）が追加されている
- [x] 既存テスト `padding_is_normalized_white_and_valid_mask_matches_content` がパスする
- [x] `cargo clippy --all-targets -- -D warnings` がクリーン

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- なし（コメント変更のみ）

### 統合テスト
- `tests/runtime_spike.rs` の koume 関連テスト（`#[ignore]`、実モデル環境でのみ）

### 単体テスト
- `src/detect/letterbox.rs` 内の `padding_is_normalized_white_and_valid_mask_matches_content` がパスすること

## 実装アプローチ

- **Outside-In**: コメント追加のみ。既存の `padding_is_normalized_white_and_valid_mask_matches_content` テストで挙動を検証。
- **Red-Green-Refactor**: 変更前後でテストがグリーンであることを確認。

## 見積もり

1 ストーリーポイント（コメント追加のみ）

## 技術的考慮事項

- 依存関係: なし
- テスタビリティ: コードレビューでコメントの存在を確認
- 非機能要件: 保守性（前処理のエッジケース動作の明示）

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "nh.min(size)" src/detect/letterbox.rs
grep -n "nw.min(size)" src/detect/letterbox.rs
grep -n "build_detector_inputs" src/detect/letterbox.rs
```

### 実装手順
1. `src/detect/letterbox.rs` の 210-218 行目付近、`for row in 0..nh.min(size)` / `for col in 0..nw.min(size)` のループ直前にコメントを挿入
2. コメント例（英語）:
   ```rust
   // If the resized nh or nw exceeds the canvas size (oversize input), the
   // excess rows/columns are skipped and remain as white padding (already
   // filled with tables[c][255] above). This is by design: the detector input
   // is always exactly size x size.
   ```
3. `cargo clippy --all-targets -- -D warnings` で確認

### 落とし穴
- `nh.min(size)` / `nw.min(size)` は「サイズを超えない範囲でコピー」という意味。これを「サイズを超えたらエラー」と誤解しないよう、コメントで明確にする。

## Definition of Done

- [x] oversize 時の白パディング挙動コメントが `src/detect/letterbox.rs` に追加されている
- [x] `cargo clippy --all-targets -- -D warnings` がクリーン
- [x] `cargo test` がクリーン
- [x] コードレビュー完了（GitHub PR で approve）
