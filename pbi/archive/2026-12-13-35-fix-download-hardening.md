# PBI: download feature の本文上限・リダイレクト制限・キャッシュ書き込み安全化

## ユーザーストーリー
モデルをダウンロードして使う利用者として、悪意ある mirror/proxy やプロセス競合があってもディスク枯渇や cache 外書き込みが起きないでほしい、なぜなら SHA 検証前に副作用が出る設計は信頼境界を越えるから

## ビジネス価値
download feature の攻撃面（無制限ボディ・redirect 先・パス結合・Windows rename 競合）を閉じる。

## BDD受け入れシナリオ

```gherkin
Scenario: 正規の取得は従来どおり成功する
  Given 固定リビジョンの正しいボディを返すサーバ
  When  from_pretrained を呼ぶ
  Then  SHA-256 が一致しキャッシュに保存される

Scenario: 期待サイズを超えるボディは中断される
  Given 期待サイズの 10 倍のボディを流すサーバ
  When  ダウンロードする
  Then  上限到達時点で中断し .part を削除して OronoError が返る

Scenario: 許可外ホストへのリダイレクトは拒否される
  Given 許可リスト外のホストへ 302 を返すサーバ
  When  ダウンロードする
  Then  OronoError が返り何も保存されない

Scenario: cache 外を指すファイル名は拒否される
  Given filename に "../" を含む指定
  When  テスト支援 API 経由で保存を試みる
  Then  cache_dir 外には書かれず Err が返る

Scenario: rename 競合で 2 回目の実エラーが保持される
  Given rename fallback の retry も失敗する状況
  When  保存する
  Then  返る Err は 2 回目の実エラーを含む
```

## 受け入れ基準
- [x] ボディ読み取りに `take(expected_max)` 相当の上限を課す
- [x] リダイレクト先を `huggingface.co` 系等の許可ホストに限定する（または redirect 無効＋明示対応）
- [x] `__download_test_support` の filename を単一コンポーネントに検証する（または `pub(crate)` 化）
- [x] Windows fallback で他プロセスの有効ファイルを削除しない、`.part` を残す/消す方針とエラー保持を決定
- [x] `ureq` + `rustls` の純 Rust 構成を維持

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- ローカル HTTP サーバでの取得成功（既存）

### 統合テスト
- 巨大ボディ・redirect・不正 filename の各 Err

### 単体テスト
- パス検証関数（`..`、絶対パス、区切り文字）
- rename fallback のエラー合成（fault injection 用の関数引数化）

## 実装アプローチ
- Outside-In。脅威ごとに Red → Green

## 見積もり
5 SP。大きい場合は「本文上限＋redirect」と「パス/rename」の 2 本に分割（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-34 と上限定数を共有可
- テスタビリティ: Windows 固有分岐は関数を抽出して OS 非依存でテスト
- 非機能要件: ネットワーク機能は feature 任意のまま

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "__download_test_support\|rename\|Content-Length\|redirect" src/download.rs src/lib.rs
```
フェーズ0確認済み: 本文上限・redirect 制限は未実装。

### 実装手順
1. 巨大ボディの失敗テスト（Red）
2. 上限付き reader を導入
3. redirect ポリシー → パス検証 → rename の順

### 落とし穴
- HF は CDN へ redirect する。許可ホストの列挙は実測で確認する（未検証のまま断定しない）
- Content-Length は信頼せず、実読み取りバイト数で判定する

## DoD 確認メモ（2026-12-14）

- リファクタリング: `resolve_redirect` / `port_allowed` / `install_part` / `validate_asset_filename` に分割し、redirect の許可先を定数化した（`src/download.rs`）。ドキュメント: README の自動取得の節に取得時の制限を追記し、CHANGELOG に追記した。

## Definition of Done
- [x] 全BDDシナリオが自動テストとしてパスする
- [x] E2E/統合/単体のテストが揃っている
- [x] コードレビュー完了
- [x] リファクタリング完了
- [x] ドキュメント更新済み
