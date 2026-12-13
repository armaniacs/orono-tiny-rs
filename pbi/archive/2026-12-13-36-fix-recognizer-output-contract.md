# PBI: 認識器出力契約の厳格化（出力選択・steps 検証・エラー帰属）

## ユーザーストーリー
ライブラリ利用者として、モデルや backend が契約外の出力を返したときに文字が静かに欠落・誤出力せず Err で知りたい、なぜなら OCR の無言の誤りは検出が最も困難だから

## ビジネス価値
`verify_sha256=false` の custom model や backend 不具合で、誤 tensor を text として返す・末尾文字を落とす経路を塞ぐ。

## BDD受け入れシナリオ

```gherkin
Scenario: 正しい出力名の logits が使われる
  Given logits 以外の [batch,T,8708] 出力を先頭に持つ custom model
  When  認識する
  Then  label で選ばれた logits が使われる

Scenario: logits 出力が存在しない
  Given logits ラベルの出力が無いモデル
  When  認識する
  Then  "missing output" の OronoError が返る

Scenario: steps が元フレーム数より少ない
  Given backend が steps < original_frames を返す
  When  デコードする
  Then  末尾を黙って落とさず OronoError が返る

Scenario: steps が 0
  Given backend が steps = 0 を返す
  When  デコードする
  Then  全行空文字ではなく OronoError が返る

Scenario: output_outlets が失敗する
  Given output_outlets() が Err を返すモデル
  When  出力ラベルを取得する
  Then  元のエラーが保持され "missing output" に誤帰属しない
```

## 受け入れ基準
- [x] recognizer も detector 同様に label で出力を選ぶ
- [x] `steps.min(original_frames)` の前に `steps >= original_frames` を検証（padding による steps 増は許容）
- [x] `output_labels` のエラーを破棄しない
- [x] symbol binding（batch/length 名）の前提を検査し、名前不一致時は Err（無特殊化 plan を作らない）

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- fake backend が異常 steps を返す頁認識で Err

### 統合テスト
- tract で出力順を入れ替えたモデルを生成して label 選択を確認（実モデル非依存の小型 ONNX）

### 単体テスト
- steps 検証の境界（0 / original-1 / original / original+k）
- ラベル選択・エラー伝播

## 実装アプローチ
- Outside-In。Red → Green → Refactor

## 見積もり
3 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし（PBI-31 の非有限 logits 方針と整合）
- テスタビリティ: 小型合成 ONNX を `tract` で構築できるか Phase 内で確認（未検証）
- 非機能要件: ホットパスに追加コストをほぼ載せない

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "outputs.first\|output_labels\|subs.is_empty\|steps.min" src/backend/tract.rs src/recognize/mod.rs
```
フェーズ0確認済み: いずれも未対処。

### 実装手順
1. steps 異常の失敗テスト → 検証追加
2. label 選択 → エラー伝播 → symbol binding 検査

### 落とし穴
- バケット padding により steps が original より大きくなるのは正常
- ort backend 側の出力選択も同様に確認する

## DoD 確認メモ（2026-12-14）

- リファクタリング: 出力名の検証 `require_output_names` と形状検証 `validate_kibinago_logits_shape` を tract と ort が共有し、tract の出力選択は `select_output_by_label` にまとめた（`src/backend/`）。

## Definition of Done
- [x] 全BDDシナリオが自動テストとしてパスする
- [x] E2E/統合/単体のテストが揃っている
- [x] コードレビュー完了
- [x] リファクタリング完了
- [x] ドキュメント更新済み
