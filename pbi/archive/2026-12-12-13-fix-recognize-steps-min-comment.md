# PBI: recognize `steps.min(*frames)` の意図をコメントで明記

## ユーザーストーリー

メンテナーとして、`src/recognize/mod.rs` の `ctc::greedy_decode` 呼び出しで `steps.min(*frames)` が使われている理由をコードを読んだだけでわかるようにしたい。なぜなら、ONNX 出力のステップ数が `frames` より大きくなる端数ケースをどう扱うかが不明瞭で、将来の誤修正を防ぎたいから。

## ビジネス価値

- CTC デコードのステップ数制限の意図がドキュメント化され、保守性が向上する
- 認識パイプラインのエッジケース動作が明示される

## BDD 受け入れシナリオ

```gherkin
Scenario: `steps.min(*frames)` の意図がコメントで説明されている
  Given `src/recognize/mod.rs` の `recognize_lines` 関数、74 行目付近
  When `ctc::greedy_decode(row, steps.min(*frames), VOCAB_SIZE, vocab)` を読む
  Then `steps` が `frames` より大きくなる理論上のケース（ONNX 出力の端数処理）をどう扱うかを説明するコメントが存在する
```

```gherkin
Scenario: CTC デコードは frames ステップを超えない範囲で実行される
  Given 認識器の出力ステップ数 `steps` と入力フレーム数 `frames`
  When `steps > frames` の場合
  Then デコードは `frames` ステップで打ち切られる（`steps.min(*frames)` による）
```

## 受け入れ基準

- [x] `src/recognize/mod.rs` の 74 行目付近、`steps.min(*frames)` の呼び出しに、なぜ `min(*frames)` を使うかを説明するコメント（英語）が追加されている
- [x] 既存テスト `mixed_lines_are_batched_per_orientation_and_returned_in_input_order` がパスする
- [x] `cargo clippy --all-targets -- -D warnings` がクリーン

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- なし（コメント変更のみ）

### 統合テスト
- `tests/e2e_real_models.rs` の `#[ignore]` 付き E2E テスト（実モデル環境でのみ）

### 単体テスト
- `src/recognize/mod.rs` 内の `RecordingBackend` を使った既存テスト群が全パスすること

## 実装アプローチ

- **Outside-In**: コメント追加のみ。既存の `RecordingBackend` ベース単体テストで挙動を検証。
- **Red-Green-Refactor**: 変更前後でテストがグリーンであることを確認。

## 見積もり

1 ストーリーポイント（コメント追加のみ）

## 技術的考慮事項

- 依存関係: なし
- テスタビリティ: コードレビューでコメントの存在を確認
- 非機能要件: 保守性（エッジケース動作の明示）

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "steps.min" src/recognize/mod.rs
grep -n "greedy_decode" src/recognize/mod.rs
grep -n "kibinago_output_steps" tests/runtime_spike.rs
```

### 実装手順
1. `src/recognize/mod.rs` の 72-75 行目付近、`results[index] = ctc::greedy_decode(row, steps.min(*frames), ...)` の直前にコメントを挿入
2. コメント例（英語）:
   ```rust
   // `steps` is the number of output time steps from the ONNX model. It can
   // theoretically exceed `frames` due to rounding in the output length formula
   // (see kibinago_output_steps). We decode at most `frames` steps so the
   // CTC prefix matches the input frame count.
   ```
3. `cargo clippy --all-targets -- -D warnings` で確認

### 落とし穴
- `steps.min(*frames)` は「`frames` を超えない範囲でデコード」という意味。これを「`steps` と `frames` のどちらか大きい方」と誤解しないよう、コメントで明確にする。

## Definition of Done

- [x] `steps.min(*frames)` の意図コメントが `src/recognize/mod.rs` に追加されている
- [x] `cargo clippy --all-targets -- -D warnings` がクリーン
- [x] `cargo test` がクリーン
- [x] コードレビュー完了（GitHub PR で approve）
