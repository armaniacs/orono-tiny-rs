# PBI: 退化・NaN quad の拒否と非有限 logits エラーの行特定

## ユーザーストーリー
ライブラリ利用者として、不正な quad や NaN logits でどの行が原因か分かる Err を受け取りたい、なぜなら 127 行中 1 行の異常を特定できないと運用で調査できないから

## ビジネス価値
退化 quad から「捏造 crop」が生成される経路を塞ぎ、異常時の調査可能性を上げる。

## BDD受け入れシナリオ

```gherkin
Scenario: 正常な quad は従来どおり rectify される
  Given 非退化の DetectedLine
  When  rectify する
  Then  従来と同一の crop が得られる

Scenario: 退化 quad は拒否される
  Given 4 点が同一座標の quad
  When  recognize_detected を呼ぶ
  Then  OronoError が返り crop は生成されない

Scenario: NaN を含む quad は拒否される
  Given 座標に NaN を含む quad
  When  recognize_detected を呼ぶ
  Then  OronoError が返る

Scenario: 非有限 logits のエラーから行を特定できる
  Given 127 行中 80 行目の後続 step に NaN logits
  When  認識する
  Then  エラーに行 index と orientation が含まれる
```

## 受け入れ基準
- [x] `projective_map` の特異行列（全ゼロ返却）と `NaN.max(2.0)` 通過を検出して Err
- [x] rectify.rs の `.is_some()` 固定テストを正しい期待（退化は None/Err）に更新
- [x] 非有限 logits エラーに line index・orientation（可能なら quad）を付与
- [x] テストは後続 step・非先頭 member・padding step を網羅

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 退化 quad を含む DetectedLine 群で頁全体の Err と行特定

### 統合テスト
- バッチ内 member 位置別の NaN 注入

### 単体テスト
- `projective_map` の行列式境界、NaN/Inf 入力
- CTC デコードの step 位置別 NaN

## 実装アプローチ
- Outside-In。既存の固定テストを Red にしてから修正

## 見積もり
3 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-31（非有限方針）
- テスタビリティ: エラー型に行コンテキストを持たせる方針は PBI-38 と整合
- 非機能要件: 検査は行あたり O(1)

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "projective_map\|is_some()" src/recognize/rectify.rs
grep -n "non-finite\|NonFinite" src/recognize/ctc.rs src/recognize/mod.rs
```
フェーズ0確認済み: 退化検査・行コンテキストは未実装。

### 実装手順
1. 退化 quad の Red テスト → 判定追加
2. エラーに行コンテキストを付与（batch 内 member → 元 line index の対応を保持）

### 落とし穴
- 並列・バケット後は member 順が元順と異なる。元 index への写像を忘れない
- 微小だが正当な quad を誤拒否しない閾値を実測で決める

## DoD 確認メモ（2026-12-14）

- リファクタリング: 退化判定を `rectify::is_degenerate` / `crop_frames` に集約し、行の文脈付与は `recognize_lines_with_budget` で行う。ドキュメント: CHANGELOG と `recognize_detected` の rustdoc に記載済み。

## Definition of Done
- [x] 全BDDシナリオが自動テストとしてパスする
- [x] E2E/統合/単体のテストが揃っている
- [x] コードレビュー完了
- [x] リファクタリング完了
- [x] ドキュメント更新済み
