# PBI: redirect ポリシーの定数重複と scheme 比較を整理する

## ユーザーストーリー
メンテナとして、redirect 許可ポリシーの定数と判定を1箇所で一貫させたい、なぜなら `"cdn.hf.co"` がリテラルで重複しており、origin の port 一致判定が scheme を見ないため `http://host:9999` から `https://host:9999` への redirect も「origin と同じ」とみなされるから。

## ビジネス価値
- 許可ホスト定数の変更が 1 箇所で済み、判定の追従漏れがなくなる。
- port の例外が「origin と同一 authority」であることが厳密になり、例外の範囲が将来広がらない。

## BDD受け入れシナリオ

```gherkin
Scenario: apex ホストが定数から導出される
  Given ALLOWED_REDIRECT_HOST_SUFFIX が ".cdn.hf.co"
  When 許可ホストを判定する
  Then "cdn.hf.co" と "us.aws.cdn.hf.co" が許可される
  And 定数を変えると両方の扱いが追従する

Scenario: scheme が違う port は origin 扱いしない
  Given origin が http://127.0.0.1:9999/resolve/f
  When Location が https://127.0.0.1:9999/x
  Then port 9999 は許可されない（origin の authority ではない）

Scenario: https の upgrade 自体は壊さない
  Given origin が http://127.0.0.1:9999/resolve/f
  When Location が https://us.aws.cdn.hf.co/x
  Then 許可される（port なし）
```

## 受け入れ基準
- [x] apex ホストが `ALLOWED_REDIRECT_HOST_SUFFIX` から導出されている
- [x] origin port の例外は scheme も一致する場合のみ適用される
- [x] 既存の redirect ポリシーテストと相対 redirect の統合テストが通る
- [x] 許可/拒否の理由がエラーメッセージとコメントから分かる（`host is not allowed` / `port is not allowed`）

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 該当なし（純関数）。

### 統合テスト
- `same_origin_relative_redirect_is_followed` が通る（origin port の例外が維持されること）。

### 単体テスト
- `resolve_redirect` のテーブルに `https://127.0.0.1:9999`（http origin から）を拒否として追加。
- 定数から導出した apex と subdomain の許可。

## 実装アプローチ
- **Red**: scheme 不一致の port と apex 導出のテストを追加。
- **Green**: `host_allowed` のリテラルを定数由来に、`port_allowed` に origin scheme を渡して比較。
- **Refactor**: `port_allowed` の引数を `origin: (&str, &str)`（scheme, authority）にまとめる。

## 見積もり
1 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-52
- テスタビリティ: `resolve_redirect` は純関数。
- 非機能要件: なし（文字列比較のみ）。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "cdn.hf.co\|fn port_allowed" src/download.rs
```

確認済み（2026-12-14）: `src/download.rs:277` は `host == origin_host || host == "cdn.hf.co" || host.ends_with(ALLOWED_REDIRECT_HOST_SUFFIX)`。`port_allowed` は host と port のみ比較する。

### 実装手順
1. テストを追加（Red）。
2. `host_allowed` を `let apex = ALLOWED_REDIRECT_HOST_SUFFIX.trim_start_matches('.');` で導出。
3. `port_allowed(authority, scheme, origin_scheme, origin_authority)` にして、origin 例外は `scheme == origin_scheme` のときだけ。

### 落とし穴
- scheme upgrade（http → https）自体は許可し続ける。port 付きの同一 authority だけを例外から外す。
- `fetch_following_redirects` は origin の scheme を `split_url(origin)` から取得して渡す。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
