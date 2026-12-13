# PBI: verify_sha256=false 時の最低限検査と from_pretrained の二重読み込み削減

## ユーザーストーリー
ライブラリ利用者として、検証を無効化したときも空/破損モデルが明確なエラーになり、from_pretrained がモデルを 2 回読まないでほしい、なぜなら BackendInit への誤帰属で調査が遅れ、マルチワーカーでメモリが増幅するから

## ビジネス価値
エラー帰属の正確化と、約 22MB の不要コピー・二重ハッシュ削減。manifest の revision と checksums の不整合検出。

## BDD受け入れシナリオ

```gherkin
Scenario: 空ファイルは検証無効でも明確に拒否される
  Given verify_sha256=false で空の model ファイル
  When  from_dir を呼ぶ
  Then  ModelFormat 相当の Err（BackendInit ではない）

Scenario: from_pretrained はモデルを一度だけ読む
  Given キャッシュ済みモデル
  When  from_pretrained を呼ぶ
  Then  検証と読み込みの read は各ファイル 1 回

Scenario: manifest の revision と checksums が不整合ならテストが失敗する
  Given revision だけを更新した manifest
  When  整合性テストを実行する
  Then  失敗する
```

## 受け入れ基準
- [ ] 検証無効でも最小サイズ・ONNX ヘッダの簡易検査
- [ ] 検証→読み込みを 1 パスに統合（hash しながら保持）
- [ ] `from_bytes` の `to_vec()` コピー削減（所有権を受ける API か `Arc<[u8]>`）
- [ ] revision と checksums の対応を 1 つの定義から導出、またはテストで結合

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 検証無効＋破損モデルで Err 種別を確認

### 統合テスト
- read 回数カウント付きの注入可能な reader

### 単体テスト
- ヘッダ検査境界、manifest 整合

## 実装アプローチ
- Outside-In。API 変更を伴う場合は PBI-38 と同時期に実施

## 見積もり
5 SP（要チームでの見積もり）。分割候補: 誤帰属修正 / 二重読み込み削減

## 技術的考慮事項
- 依存関係: PBI-34（読み込み経路を共有）、PBI-38
- 非機能要件: メモリピーク削減は実測で確認

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "verify_sha256\|to_vec\|from_dir" src/loader.rs src/lib.rs src/manifest.rs
```
フェーズ0確認済み: 未対処。

### 実装手順
1. 誤帰属の Red テスト → 簡易検査 → 読み込み統合

### 落とし穴
- ONNX は protobuf でマジックバイトが無い。「ヘッダ検査」は実現可能な範囲（最小サイズ・先頭構造）に留め、過信しない

## Definition of Done
- [ ] 全BDDシナリオが自動テストとしてパスする
- [ ] E2E/統合/単体のテストが揃っている
- [ ] コードレビュー完了
- [ ] リファクタリング完了
- [ ] ドキュメント更新済み
