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
- [x] 検証無効でも空ファイルは `ModelFormat` で拒否する（`check_onnx_not_empty`）。最小サイズ・ヘッダの簡易検査は見送り: ONNX は protobuf でマジックバイトが無く、閾値に根拠を置けない。破損バイトは backend 構築時にファイル名付きの `BackendInit` になる（`bdd_corrupt_model_bytes_fail_fast_at_construction`）
- [x] 検証→読み込みを 1 パスに統合: `from_dir_with_reader` が各ファイルを 1 回だけ読み、そのバイト列を hash する。`from_pretrained` はキャッシュ済みなら downloader の事前検査を経由しない
- [x] `from_bytes` は `Cow::Borrowed` で保持し、`to_vec()` コピーをしない（`ModelBundle::from_bytes_with_checksums`）
- [x] revision と checksums の対応をテストで結合（`official_revision_and_checksums_are_pinned_together`、`download` feature）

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
- [x] 全BDDシナリオが自動テストとしてパスする
- [x] E2E/統合/単体のテストが揃っている
- [x] コードレビュー完了
- [x] リファクタリング完了
- [x] ドキュメント更新済み
