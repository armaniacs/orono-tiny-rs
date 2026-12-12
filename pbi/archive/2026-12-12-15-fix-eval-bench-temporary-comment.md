# PBI: eval_bench `join_lines_for_eval` を評価ハーン専用・暫定実装と明記

## ユーザーストーリー

メンテナーとして、`examples/eval_bench/main.rs` の `join_lines_for_eval` 関数が「評価ハーン専用の暫定実装であり、本クレートの契約の一部ではない」ことをコメントで明示したい。なぜなら、読み順整序は `orono-tiny` コアに意図的に含まれておらず、この関数はあくまで評価用の近似実装であることが、将来の誤用を防ぐため。

## ビジネス価値

- 読み順整序の責務境界が明確になり、コアクレートへの読み順整序持ち込みを防止できる
- 評価ハーンの機能限定性がドキュメント化される

## BDD 受け入れシナリオ

```gherkin
Scenario: `join_lines_for_eval` が評価ハーン専用・暫定実装であることがコメントで説明されている
  Given `examples/eval_bench/main.rs` の `join_lines_for_eval` 関数、221-261 行目
  When 関数のドキュメントコメントを読む
  Then 「評価ハーン専用」「読み順整序は `orono-tiny` コアの契約外」「暫定実装」を明記するコメントが存在する
```

```gherkin
Scenario: `join_lines_for_eval` は垂直行を 450px 帯域分割＋右左逆順でソートする
  Given 複数の垂直行と水平行を含む `TextLine` スライス
  When `join_lines_for_eval` を呼び出す
  Then 水平行は上から下へ、垂直行は上端 y を 450px で帯域分割し、帯域内は右から左へソートされる
```

## 受け入れ基準

- [x] `examples/eval_bench/main.rs` の `join_lines_for_eval` 関数に、「評価ハーン専用・暫定実装」かつ「読み順整序は `orono-tiny` コアの契約外」を明記するドキュメントコメント（英語）が追加されている
- [x] 既存テスト `cargo test` がクリーン（評価ハーンはテスト対象外だがコンパイルは通ること）
- [x] `cargo clippy --all-targets -- -D warnings` がクリーン

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- なし（コメント変更のみ）

### 統合テスト
- `examples/eval_bench/main.rs` が `--release` でコンパイル・実行可能であること

### 単体テスト
- 評価ハーンに単体テストはない（`examples/eval_bench/metrics.rs` の `character_error_rate` 等は別モジュール）

## 実装アプローチ

- **Outside-In**: コメント追加のみ。`examples/eval_bench/main.rs` のコンパイル確認で十分。
- **Red-Green-Refactor**: 変更前後で `cargo build --example eval_bench` が通ることを確認。

## 見積もり

1 ストーリーポイント（コメント追加のみ）

## 技術的考慮事項

- 依存関係: なし
- テスタビリティ: コードレビューでコメントの存在を確認
- 非機能要件: 保守性（責務境界の明示）

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "join_lines_for_eval" examples/eval_bench/main.rs
grep -n "Reading order is intentionally outside" examples/eval_bench/main.rs
```

既に「暫定実装」に関する記述がある場合は、この PBI は不要。

### 実装手順
1. `examples/eval_bench/main.rs` の 216-221 行目付近、`join_lines_for_eval` のドキュメントコメントを拡張
2. コメント例（英語）:
   ```rust
   /// Evaluation-only reading-order helper so page-level CER compares consistently against GT.
   ///
   /// This is a **provisional, eval-bench-only implementation** of reading order. It is
   /// intentionally NOT part of `orono-tiny` core: reading-order sequencing (XY-Cut / Koruri)
   /// is delegated to the caller (e.g. `pdfukei`). Do not promote this function to the core crate.
   ///
   /// Sorts horizontal lines top-to-bottom (then left-to-right) before vertical lines grouped into
   /// top-to-bottom tiers (by top-edge y relative to the uppermost vertical line) and sorted
   /// right-to-left within each tier.
   fn join_lines_for_eval(lines: &[TextLine]) -> String {
   ```
3. `cargo clippy --all-targets -- -D warnings` で確認

### 落とし穴
- この関数をコアクレートに移植しようとする誘惑に対して、「評価ハーン専用・暫定」であることを明確にする。

## Definition of Done

- [x] `join_lines_for_eval` に「評価ハーン専用・暫定実装」コメントが `examples/eval_bench/main.rs` に追加されている
- [x] `cargo clippy --all-targets -- -D warnings` がクリーン
- [x] `cargo build --example eval_bench` が通る
- [x] コードレビュー完了（GitHub PR で approve）
