# PBI: backend/検出後処理の panic 変換と入力検証の一本化

## ユーザーストーリー
ライブラリ利用者として、内部不変条件の破壊や不正長バッファでも panic せず原因の分かる Err を受け取りたい、なぜなら panic は呼び出し側プロセスを巻き込み、原因も潰れるから

## ビジネス価値
release/debug で挙動が異なる `debug_assert`、panic payload の消失、検証ロジックの 3 重複、長さ未検証による silent corruption を解消する。

## BDD受け入れシナリオ

```gherkin
Scenario: 非連続 tensor でも release と debug で同じ Err になる
  Given plain_view_slice に不正な view
  When  推論結果を取り出す
  Then  debug でも panic せず OronoError が返る

Scenario: detector の panic が Err に変換される
  Given detector が panic する mock
  When  run_detector を呼ぶ
  Then  OronoError が返り payload の要約を含む

Scenario: recognizer 入力の検証が 1 箇所に集約される
  Given batch=0 / frames=0 / 長さ不一致の入力
  When  tract と ort の両 backend で検証する
  Then  同一の共有 validator が同一の Err を返す

Scenario: 長さ不一致の検出 logits は拒否される
  Given logits.len() != width*height*channels
  When  expand_detector_logits を呼ぶ
  Then  Err が返り別チャネルを読まない

Scenario: RGB バッファ長が不正な letterbox 入力
  Given rgb.len() != width*height*3
  When  letterbox を呼ぶ
  Then  Err が返り worker は panic しない
```

## 受け入れ基準
- [ ] `plain_view_slice` の `debug_assert` を Err に統一
- [ ] `run_detector` / `for_each_chunk_mut` fast path で panic を捕捉し、payload 文字列を保持（detector crash と mock panic を区別）
- [ ] 「batch>=1, frames>=1, len==batch*frames*16*64」を 1 つの validator に集約し空 tensor 契約も統一
- [ ] pse / contour の長さ検証、contour の partial chain を closed として返さない
- [ ] letterbox 入力の長さ検証

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 不正バッファを注入した fake backend で頁認識が Err

### 統合テスト
- tract/ort の validator 共有を同一テストベクタで確認

### 単体テスト
- 各境界（空、1 要素不足、1 要素超過）
- contour の anti-hang guard 発動時の戻り値

## 実装アプローチ
- Outside-In。重複排除は Green の後の Refactor で行う

## 見積もり
5 SP。大きければ「panic 変換」と「検証集約」で分割（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-36 と同ファイルを触るため順序調整
- テスタビリティ: panic 注入は mock backend で

## 実装者向け注記

### 現状コードの確認
```bash
grep -rn "debug_assert\|parallel worker panicked\|valid_recognizer_input" src/
```
フェーズ0確認済み: 未対処。

### 実装手順
1. 各 Err 期待テスト（Red）→ validator 集約 → panic 変換

### 落とし穴
- `catch_unwind` は `UnwindSafe` の根拠コメントが要る（PBI-10 の方針）
- anti-hang guard の挙動変更は検出結果を変え得る。golden を確認

## Definition of Done
- [ ] 全BDDシナリオが自動テストとしてパスする
- [ ] E2E/統合/単体のテストが揃っている
- [ ] コードレビュー完了
- [ ] リファクタリング完了
- [ ] ドキュメント更新済み
