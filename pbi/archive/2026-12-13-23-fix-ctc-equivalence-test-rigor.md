# PBI: CTC 等価テストの裏付け強化（許容差の根拠と NaN 行の固定）

## レビュー指摘

- `R-07`（Suggestion #4）: 「等価テストが f64 版との差を bound する」主張に対し許容差 `1e-6` は f32 の eps（≈1.2e-7）の約8倍で緩い（`src/recognize/ctc.rs:175,187`、既存 `:110`）。
- `R-12`（Suggestion #9）: 行に `NaN` が含まれると `val > best_val` が全て false になり、`row[0]` が NaN の場合は argmax が blank(0) に落ちて文字が無言で欠落する。新規の「extreme logits」テストは ±Infinity のみを扱う（`src/recognize/ctc.rs:196-203`）。
- なお `f32::exp` 化は confidence のみに影響し、文字列は構造的に不変である。この主張はテストより強く、CHANGELOG の表現を「構造的に不変」と書く方が正確。

## ユーザーストーリー

ライブラリメンテナとして、CTC 信頼度の等価性テストが「主張を壊したら落ちる」状態になっていてほしい、なぜなら緩い許容差や未定義の NaN 挙動は、退行を検出せずに安心感だけを与えるから

## ビジネス価値

- 信頼度の等価性主張が、どの程度の差まで許すのかを数値根拠つきで説明できる
- NaN 入力時の文字欠落という暗黙挙動を、意図として固定するか別 PBI で修正するかを決定できる
- 測定方法: 各テストについて「主張を壊す変更を入れると失敗する」ことを手元で確認（変異テスト）

## BDD受け入れシナリオ

```gherkin
Scenario: 信頼度の許容差が f32 精度に比例する
  Given ランダム logits（1・2・17・200 ステップ）と極端 logits（1e30・±Infinity）がある
  When  最適化実装と参照実装の confidence を比較する
  Then  差が f32 の 4 ULP 相当以下である

Scenario: NaN を含む行の挙動がテストで固定される
  Given 行頭が NaN、または途中に NaN を含む logits がある
  When  CTC デコードする
  Then  文字欠落が起きるか OronoError になるかが、テストで明示された期待どおりである

Scenario: 文字列は exp の精度に依存しない
  Given 同じ logits に対して f64 exp と f32 exp の2経路がある
  When  デコードする
  Then  テキストが完全一致し、confidence のみが 4 ULP 以内で異なる
```

## 受け入れ基準

- [ ] 許容差を `4.0 * f32::EPSILON` 相当（confidence のスケールを考慮した式）へ変更し、根拠コメントを更新する
- [x] NaN 行（行頭 NaN / 途中 NaN / 全 NaN）のテストを追加し、期待挙動（現状は「行頭 NaN で文字が落ちる」）を明文化する。バグと判断する場合は本 PBI では固定のみ行い、修正は別 PBI として起票する（PBI-31）
- [ ] `max_softmax_probability` の doc comment を「等価テストが差を bound する」から、実際の許容差と根拠に合わせた表現へ更新する
- [ ] CHANGELOG の「decoded text is unchanged」を「文字列は構造的に不変（exp は confidence のみに影響）」と明確化する
- [ ] 変異テストの記録（壊した内容と、失敗したテスト名）を PBI に残す
- [ ] 既存の 99 passed を維持し、公開 API に変更なし
- [ ] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 実モデル合成 10 頁で confidence 差が新しい許容差に収まることを確認（PBI-25 の `#[ignore]` テストと併用可）

### 統合テスト

- なし（本 PBI は単体テストと doc の質に閉じる）

### 単体テスト

- `decode_matches_reference_on_random_and_extreme_logits` の許容差を厳格化
- NaN 行（行頭 NaN / 途中 NaN / 全 NaN）のテスト
- 参照実装と最適化実装の差が「exp の精度差のみ」であることを、argmax と collapsing の一致で確認

## 実装アプローチ

- **Outside-In**: まず許容差を厳格化して現行実装でパスすることを確認（失敗するなら差の内訳を調査）
- **Red-Green-Refactor**: 各テストに対し「意図的に壊す」変異を入れて失敗を確認 → 戻す
- **リファクタリング**: 参照実装の重複（argmax と collapsing）を、差分（exp の精度）だけが異なる形に整理する

## 見積もり

2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし
- テスタビリティ: すべて純関数レベルのテストで、モデル不要
- 非機能要件: なし
- 関連: tract テンソル変換テストの実効性は PBI-24 で扱う（本 PBI は CTC に限定）

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# 許容差と参照実装を確認
sed -n '44,60p' src/recognize/ctc.rs
sed -n '115,190p' src/recognize/ctc.rs
# extreme logits テストが ±Infinity のみであることを確認
sed -n '190,205p' src/recognize/ctc.rs
# NaN の扱いが無いことを確認
grep -n "NAN\|is_nan" src/recognize/ctc.rs
```

確認済み（2026-12-13）: 許容差は `1e-6`（`:175`、`:187`、既存 `:110`）。NaN を扱うテスト・分岐は無い。exp は `max_softmax_probability` 内の 1 行のみで、文字列生成には関与しない。

### 実装手順

1. 許容差を厳格化し、現行実装でパスすることを確認する（パスしなければ差の内訳を記録）。
2. NaN テストを追加し、現状挙動を観測して期待値として固定する。文字欠落が問題なら issue 化して PBI を分ける。
3. doc comment と CHANGELOG の表現を、実際の許容差と構造的不変性に合わせて更新する。
4. 各テストに変異を入れて落ちることを確認し、その記録を本 PBI の「実装結果」に残す。

### 落とし穴

- `f32::EPSILON` は 1.0 近傍の相対精度。confidence が 0.01 程度のときの絶対差は `eps * confidence` で評価する（固定の絶対値にしない）。
- NaN を「エラーにすべき」と決めると、`OronoError` の追加は公開挙動の変更になる。まずは挙動の固定に留める。
- 変異テストは CI に載せない（手元確認のみ）。確認した変異と結果を PBI に記録する。
- 参照実装は argmax と collapsing を本番と共有していないため、そこに共通バグがあっても検出できない。本 PBI の責務は exp 精度と NaN であり、その前提をコメントに書く。

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする
- [x] 変異テストの記録（壊した内容と失敗したテスト名）が PBI に残っている
- [x] テストカバレッジが基準を満たす（単体）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了（NaN 残課題は PBI-31 で追跡）
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（CHANGELOG の主張表現、`pbi/README.md` ステータス）

## 実装結果（2026-12-13）

ステータス: DONE_WITH_CONCERNS（NaN 行の扱いは現状固定のみ。下記「残課題」）

### 変更ファイル

- `src/recognize/ctc.rs`
- `CHANGELOG.md`
- `pbi/2026-12-13-23-fix-ctc-equivalence-test-rigor.md`（本節）

### 変更内容

- テストヘルパ `ulp_bound(scale) = 4.0 * f32::EPSILON * scale` を追加し、既存 `:110` と等価テストの許容差 `1e-6` を全て置換。confidence のスケールに比例するため、0.01 付近では絶対許容差が約 100 分の 1 になる。
- `decode_matches_reference_on_random_and_extreme_logits` は 1・2・17・200 ステップのランダム logits と 1e30・±Infinity の極端 logits で confidence 差を 4 ULP 以下に制約。テキスト一致アサーションに BDD シナリオ 3（exp 精度は文字列に影響しない）の対応コメントを追加。
- 新規テスト `nan_rows_pin_current_behavior`:
  - 行頭 NaN（`row[0] = NaN`, `row[5] = 9.0`）→ `("", 0.0)`。`val > NaN` が常に false のため argmax が blank(0) に落ち、文字が無言で欠落する。
  - 途中 NaN（`row[3] = NaN`, `row[5] = 9.0`）→ `("<5>", 0.0)`。argmax は有限ピークが勝つが、`exp(NaN - max)` で softmax 分母が NaN になり guard が 0.0 に落とす。文字は出るが confidence は 0、しかも `kept` には数えられるため平均を希釈する。
  - 全 NaN → `("", 0.0)`。
- `max_softmax_probability` の doc comment を「equivalence test bounds the difference」から、4 ULP・confidence スケール比例・`f32::exp` の誤差＋最終丸めの根拠、および NaN 行が 0.0 になる事実へ更新。
- 参照実装 `reference_greedy_decode` に、argmax/collapsing を意図的に共有せず独立コピーで相互検証している前提（共通バグは本テストの責務外）をコメント。
- `CHANGELOG.md`: 「Decoded text is unchanged」→「Decoded text is structurally unchanged (`exp` only affects the confidence, never argmax or CTC collapsing)」+ 4 ULP の等価テストの言及。

### 検証コマンドと結果

- `rustfmt --check src/recognize/ctc.rs` → OK
- `cargo clippy --all-targets -- -D warnings` → No issues found
- `cargo test --lib recognize::ctc` → 6 passed, 1 ignored
- `cargo test` → 106 passed, 6 ignored（並行実装中の他 PBI のテストを含む全体値）

### 変異テスト記録（手元確認のみ、全て revert 済み）

| # | 壊した内容 | 結果 |
|---|---|---|
| M1 | `greedy_decode` の confidence に `* (1.0 + 5.0 * f32::EPSILON)`（約 5 ULP）を乗算 | 新しい 4 ULP 許容差では `decode_matches_reference_on_random_and_extreme_logits` が FAILED（steps=1: delta 1.397e-9 > bound 1.131e-9）。同じ変異のまま旧 `1e-6` 許容差へ一時的に戻すと CTC テスト全パス → 厳格化が実際に検出力を上げていることを確認 |
| M2 | `max_softmax_probability` の `if p.is_finite() { p } else { 0.0 }` guard を削除 | `nan_rows_pin_current_behavior` FAILED（left `("<5>", NaN)` / right `("<5>", 0.0)`） |
| M3 | 本番 argmax の初期値 `best_val = row[0]` を `f32::NEG_INFINITY` に変更 | `nan_rows_pin_current_behavior` FAILED（行頭 NaN が `("<5>", 0.0)` になり期待 `("", 0.0)` と不一致） |
| M4 | 本番 argmax の比較 `val > best_val` を `val >= best_val` に変更 | `all_blank_yields_empty_text_and_zero_confidence` と `decode_matches_reference_on_random_and_extreme_logits` FAILED（全ゼロ行が `<8707>` になる） |
| M5 | collapsing 条件から `&& best_idx != prev` を削除 | `repeated_frames_collapse_and_blank_separates_repeats` FAILED（left `<1><1><2><3>` / right `<1><2><3>`） |
| M6 | `max_softmax_probability(row, best_val)` を `(row, best_val - 1.0)` に変更 | `confidence_is_the_mean_max_softmax_of_emitted_frames_only` FAILED（0.36787286 vs 0.9999820538, bound 4.768e-7） |

### 残課題・懸念

- **NaN logits の扱いは未決定**: 行頭 NaN の文字欠落と、NaN を含む発話フレームの confidence 0.0（分母の希釈つき）は現状固定しただけ。`OronoError` での拒否か `-inf` への正規化か、現状維持かを決める PBI-31 を起票した（`pbi/2026-12-13-31-fix-nonfinite-logits-policy.md`）。
- `pbi/README.md` のステータス更新はコントローラ担当のため未実施。

