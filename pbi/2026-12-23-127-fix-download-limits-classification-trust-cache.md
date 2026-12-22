# PBI: download/loader の資産上限・エラー分類・URL 信頼判定・キャッシュ管理を整理する（fix）

## ユーザーストーリー
運用者として、壊れた/巨大なキャッシュが再取得で直り、リダイレクトの検証と実際の接続先が食い違わず、落ちたプロセスの一時ファイルが蓄積しないでほしい。

## 優先度
- 順位: 10 / 20（C13 RICE 1.28）、17 / 20（C12 0.60）、20 / 20（C15 0.20）を統合（同一サブシステムのため PBI-127）
- 根拠: 信頼境界と回復性の構造課題。`holistic-code-improvement` 2026-12-23 ラウンド C12 + C13 + C15。

## BDD受け入れシナリオ

```gherkin
Scenario: 巨大なキャッシュは再取得で回復する
  Given 上限を超えるキャッシュ済みアセット
  When from_pretrained がキャッシュを読む
  Then サイズ違反は ModelFormat として扱われ、ダウンロード経路へフォールバックする

Scenario: リダイレクトの検証と接続先が同じパーサを共有する
  Given backslash・タブ・userinfo を含む Location
  When リダイレクトを解決する
  Then 検証したホストと接続先がずれず、危険な形は拒否される

Scenario: 落ちたプロセスの残骸を回収する
  Given 1 時間以上前の .part ファイルと 10 分以上前のロック
  When ダウンロードを開始する
  Then 古い .part は削除され、古いロックは回収され、新しいファイルは残る
```

## 受け入れ基準
- [x] アセット上限を `manifest::AssetByteLimits` の 1 テーブルに集約し、downloader もそこから上限を得る
- [x] キャッシュ検証はファイルサイズを先に確認してから SHA-256 を計算する
- [x] サイズ違反は全ロード経路で `ModelFormat` に統一し、`from_pretrained` の回復判定と整合させる
- [x] redirect の解決・検証を、HTTP クライアントと同じ WHATWG パーサ（既存の `url` 依存）で行う
- [x] 1 時間以上前の `.part` の掃除と、アセット単位のプロセス間ロック（古いロックは回収）を追加する
- [x] 公開 API・エラー variant は不変（分類の変更のみ）

## テスト戦略
- 単体（download）: サイズ超過キャッシュの無効化、古い `.part` の削除、ロックの排他・解放・回収、パーサ差の回帰。
- 単体（loader）: サイズ境界が `ModelFormat` になること。
- 回帰: download feature のテスト一式。

## 見積もり
13 ストーリーポイント（C13 5 + C15 5 + C12 8 を統合・調整）。

## Definition of Done
- [x] 全 BDD シナリオがテストで確認される
- [x] `cargo fmt` / `cargo clippy --all-targets --features download -- -D warnings` / `cargo test --features download` が通る
- [x] 公開 API は不変
- [x] CHANGELOG 更新
