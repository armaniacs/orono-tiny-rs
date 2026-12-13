# PBI: 非有限 logits（NaN/Infinity）の方針を決定し、文字欠落を黙認しない

## レビュー指摘

- PBI-23 の残課題: 行頭が NaN の logits 行では `val > best_val` が常に false になり、argmax が blank(0) に落ちて文字が無言で欠落する。途中 NaN では文字は出るが confidence が 0.0 になり、平均を希釈する。
- PBI-23 は現状挙動を `nan_rows_pin_current_behavior` で固定しただけで、修正方針は決めていない（`pbi/2026-12-13-23-fix-ctc-equivalence-test-rigor.md` の「残課題・懸念」）。
- 実モデル（公式 INT8 ONNX）は通常 NaN を出さないが、モデル破損・異常入力・将来のランタイム更新で発生し得る。OCR の文字欠落は静かに起きると利用側で検知できない。

## ユーザーストーリー

ライブラリメンテナとして、非有限 logits が来たときに「文字が無言で消える」のではなく、決めた方針（エラーまたは明示的な正規化）で扱いたい、なぜなら OCR の欠落は下流の帳票処理で気づかれず、誤った結果を確定させてしまうから

## ビジネス価値

- 非有限 logits の挙動がコード・テスト・ドキュメントで一意になり、利用者が検知・リトライ・ログ出力を判断できる
- 正常な実モデル出力（有限 logits）のテキスト・confidence・性能は一切変えない
- 測定方法: NaN / ±Infinity の単体テスト、fake backend 経由の統合テスト、実モデル合成 10 頁の CER 不変

## 方針候補（実装前に 1 つ選ぶ）

| 案 | 挙動 | 長所 | 短所 |
|---|---|---|---|
| A. エラー | 非有限 logits を検出したら `OronoError::Inference` を返す | 静かな欠落がなく、呼び出し側が検知できる | 1 行の異常で頁全体が失敗する |
| B. blank 正規化 | 非有限値を `-inf` として blank 扱いにし、confidence の定義を明記 | 頁を止めずに欠落を明示できる | 文字欠落自体は残る。confidence の意味を再定義する必要がある |
| C. 現状維持 | 現状挙動を文書化するだけ | 変更が最小 | 文字欠落が黙認されたまま |

推奨: **A**。`TextLine` にエラー状態を追加する公開 API 変更を避けつつ、静かな欠落を防げるため。頁全体を止めたくない利用者は、呼び出し側で頁を分割・リトライできる。B を選ぶ場合は、非有限値を blank に落としたことを `TextLine` から判別できない点を制約として明記する。

## 決定（2026-12-13）

**方針 A を採用する。** 非有限 logits（`NaN` / `±Infinity`）を検出したら `OronoError::Inference` を返し、その頁の認識をエラーにする。静かな文字欠落より、呼び出し側が検知できる失敗を優先する。`TextLine` の公開 API は変更しない。

## BDD受け入れシナリオ

```gherkin
Scenario: 行頭 NaN は無言の文字欠落にならない
  Given 行頭が NaN、途中に有限のピークがある logits 行がある
  When  CTC デコードする
  Then  OronoError::Inference が返り、テキストは返らない

Scenario: 途中 NaN の confidence が黙って 0 にならない
  Given 途中に NaN、別の位置に有限のピークがある logits 行がある
  When  CTC デコードする
  Then  OronoError::Inference が返り、confidence 0.0 の文字列は返らない

Scenario: 正常な有限 logits は現行と完全一致する
  Given 通常の実モデル出力（有限値のみ）がある
  When  認識する
  Then  テキスト・confidence は現行とビット一致し、合成 10 頁の CER も不変である

Scenario: 全 NaN / ±Infinity 行でもプロセスを落とさない
  Given 全要素が NaN、または +Infinity / -Infinity を含む logits 行がある
  When  CTC デコードする
  Then  OronoError::Inference が返り、panic しない
```

## 受け入れ基準

- [x] 方針 A/B/C のいずれかを選び、本 PBI に決定理由を記録する（方針 A）
- [x] `greedy_decode` の入口または `recognize_lines` 側で非有限 logits を検出する（`f32::is_finite`）
- [x] 方針 A: `OronoError::Inference` に「非有限 logits を検出した」ことを示すメッセージを追加し、頁画像や文字列などの個人データを含めない
- [x] 方針 B は採用しない（N/A）
- [x] `nonfinite_rows_are_rejected` で行頭 NaN / 途中 NaN / 全 NaN / ±Infinity を固定する
- [x] fake backend 経由で「非有限 logits を含む頁」の挙動を統合テストで固定する
- [x] 実モデル合成 10 頁のテキスト・confidence・CER が不変（正常系は有限 logits のみ）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 実モデル合成 10 頁（既存の `eval_bench`）で CER が `13.83%` のままであること（正常系の回帰）

### 統合テスト

- `RecordingBackend` / `ContentAddressedBackend` を拡張し、1 行だけ NaN を含む logits を返して、頁全体の挙動（エラーまたは正規化）を表明する
- 非有限 logits を含まない頁は現行と同一出力であることを表明する

### 単体テスト

- `greedy_decode` に行頭 NaN / 途中 NaN / 全 NaN / `+Infinity` / `-Infinity` を渡す
- 非有限値が 1 つもない場合の出力が現行とビット一致する
- 方針 A の場合、エラーに行番号や画像データが含まれないことを確認する

## 実装アプローチ

- **Outside-In**: まず「行頭 NaN で文字が消える」現状をテストで固定し、新方針の期待値で Red にする
- **Red-Green-Refactor**: 非有限検出 → 方針に応じたエラー/正規化 → 既存の等価テストと実モデル回帰を確認
- **リファクタリング**: 非有限判定を `greedy_decode` の前に 1 箇所へ寄せ、ホットループ内の分岐を増やしすぎない

## 見積もり

2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: PBI-23（CTC 等価テストの厳格化）— 完了済み
- テスタビリティ: `greedy_decode` は `src/recognize/ctc.rs` の単体テストから直接呼べる。fake backend は `src/recognize/mod.rs` の `#[cfg(test)]` に既存
- 非機能要件: 有限 logits のホットパスに `is_finite` を追加する場合、行ごとの全要素走査は既存の argmax 走査と同居できる。性能影響は要測定（合成 10 頁の認識時間が悪化しないこと）
- 公開 API: `greedy_decode` は `pub(crate)`。`TextLine` の変更は行わない（方針 A ならエラー、方針 B なら既存フィールドのまま）

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# 現状の NaN 固定テストと argmax / confidence の実装
grep -n "nan_rows_pin_current_behavior" -A 40 src/recognize/ctc.rs
grep -n "fn greedy_decode" -A 45 src/recognize/ctc.rs
grep -n "fn max_softmax_probability" -A 10 src/recognize/ctc.rs
```

確認済み（2026-12-13、実装前）: `greedy_decode` は `(String, f32)` を返し、`val > best_val` の argmax と `max_softmax_probability` の `is_finite` ガードで NaN を暗黙に処理していた。`nan_rows_pin_current_behavior` は現状挙動を固定済み。PBI-31 の実装はまだ存在しない。

### 実装手順

1. 方針 A/B/C を決め、本 PBI の「方針候補」に決定を追記する。
2. 行頭 NaN / 途中 NaN / 全 NaN / ±Infinity の期待値をテストで書き、現状との差分を確認する。
3. 方針 A なら `greedy_decode` の入口で非有限を検出して `Result` を返すか、`recognize_lines` 側で行ごとに検出して頁エラーにする。どちらでも `TextLine` の公開 API は変えない。
4. 方針 B なら非有限値を `-inf` に正規化し、`max_softmax_probability` の confidence 定義を更新する。
5. 実モデル合成 10 頁で CER・confidence・認識時間を確認する。

### 落とし穴

- `f32::NAN > x` は常に false。`partial_cmp` / `total_cmp` のどちらを使うかで挙動が変わる。方針を決めずに `total_cmp` へ置き換えると、NaN が最大値として選ばれ得る。
- 非有限検出を行ごとに全要素走査すると、8708 要素 × ステップ数のコストが増える。既存の argmax 走査と統合できないか検討する。
- 方針 A で頁全体をエラーにすると、1 行の異常で頁が落ちる。呼び出し側のリトライ単位（頁）を PBI に明記する。
- 方針 B は「文字欠落を黙認する」という PBI-23 の懸念を完全には解消しない。採用する場合は制約として明記する。
- 実モデルは NaN を出さないため、通常の CER テストだけでは退行を検出できない。単体テストと fake backend の統合テストが主判定になる。

## 実装結果（2026-12-13）

- `src/recognize/ctc.rs`: `greedy_decode` を `Result<(String, f32), OronoError>` に変更。argmax 走査内で `!val.is_finite()` を検出し、`OronoError::Inference("non-finite logit at step {t}, column {v}")` を返す。`best_val` は `f32::NEG_INFINITY` から開始するが、有限行の argmax・テキスト・confidence は現行とビット一致する。
- `src/recognize/mod.rs`: デコード呼び出しで `?` し、頁全体の `OronoError` として伝播。`RecordingBackend` に `nonfinite` を追加し、非有限 logits を含む頁がエラーになる統合テストを追加。
- テスト: `nonfinite_rows_are_rejected`（行頭 NaN / 途中 NaN / 全 NaN / ±Infinity）、`nonfinite_backend_output_is_an_error_instead_of_a_partial_page`。
- 正常系: mixed 頁の認識中央値 62.4 ms（変更前 62.4 ms、3 回中央値）、CER 0.41% 不変。合成 10 頁 CER 13.83%、`vertical_ruby` 67.57% 不変。
- 検証: `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test`（119 passed / 7 ignored）/ `cargo check --no-default-features` / `cargo doc --no-deps`。

## Definition of Done

- [x] 方針が決定され、決定理由が本 PBI に記録されている
- [x] 全BDDシナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] 正常系の実モデル合成 10 頁 CER・confidence が不変
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新、CHANGELOG）
