# PBI: download の redirect 許可ホストを最小権限にする

## ユーザーストーリー
ライブラリ利用者として、モデル取得の redirect は実際に必要なホストだけを追ってほしい、なぜなら現在は `*.hf.co` / `*.huggingface.co` の任意サブドメイン（かつ任意 port）を許可しており、サブドメイン乗っ取り時の誘導先が広いから。

## ビジネス価値
- redirect 経由で到達し得るホストを、観測済みの CDN ホストに限定できる。
- 取得内容は SHA-256 で検証されるため多層防御だが、ネットワーク到達先を絞る価値はある。

## BDD受け入れシナリオ

```gherkin
Scenario: 観測済み CDN ホストへの redirect は追う
  Given Location https://us.aws.cdn.hf.co/...
  Then 追従する

Scenario: 許可外ホストは拒否され保存されない
  Given Location https://hf.co.evil.example/x
  Then OronoError::Download が返る
  And .part ファイルが残らない

Scenario: port 付きの許可ホストは方針どおり扱う
  Given Location https://huggingface.co:8443/x
  Then 許可するか拒否するかがテストで固定されている

Scenario: https から http への downgrade は拒否
  Given 現在 URL が https
  And Location http://huggingface.co/x
  Then OronoError::Download
```

## 受け入れ基準
- [x] 許可ホストの集合が定数として 1 箇所にまとまっている（`ALLOWED_REDIRECT_HOST_SUFFIX` + origin）
- [x] `hf.co.evil.example` / `evilhf.co` / userinfo 偽装が拒否される（既存テスト維持）
- [x] port の扱いがコードとテストで明示（origin の port のみ許可、それ以外は 443/80 のみ）
- [x] 実ネットワークの観測: 2026-12-14 の curl で ONNX は 302 → `us.aws.cdn.hf.co`、vocab は 307 → 相対 `/api/resolve-cache/`（origin）を確認

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 実 Hugging Face からの取得は `#[ignore]`（ネットワーク必須）。ホスト変更時はここで気付く。

### 統合テスト
- MockServer で origin 同一ホストへの redirect を追えること、拒否時はファイルが残らないこと（既存テスト拡張）。

### 単体テスト
- `resolve_redirect` のテーブルテスト（host の可否、scheme downgrade、port）。

## 実装アプローチ
- **Red**: port 付き・未許可サブドメインの期待値をテストに追加。
- **Green**: `host_allowed` を exact match 中心に変更。
- **Refactor**: 許可ホスト定数のコメントに「観測済みホスト」と「未観測時の拡張手順」を書く。

## 見積もり
2 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-35（redirect 自前解決）
- テスタビリティ: `resolve_redirect` は純関数。
- 非機能要件: 実 HF の CDN ホストが変わるとダウンロードが失敗するため、エラーメッセージにホスト名を含める。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "host_allowed\|ALLOWED_REDIRECT_HOST_SUFFIXES" src/download.rs
```

確認済み（2026-12-13）: `src/download.rs:271` の `host_allowed` は `host == origin_host` または suffix 一致。`resolve_redirect` は host のみ検証し port は無視。テスト `redirect_policy_allows_origin_and_hf_hosts_only` が既存。

### 実装手順
1. port 付き URL と未許可サブドメインのテストを追加（Red）。
2. `resolve_redirect` で authority から port を取り出し、方針（port は常に拒否 / 既知 port のみ許可）を決めて実装。
3. 許可ホスト定数を exact match の配列へ変更（必要なら suffix はコメントで理由を残す）。
4. CDN ホスト変更時のエラーメッセージを `Location` のホスト名込みにする。

### 落とし穴
- 観測されていない地域 CDN を締め出すと実ユーザーで失敗し得る。コメントに「観測済みホスト」と拡張手順を残す。
- `https://huggingface.co.evil.com` のような suffix 偽装を、正規化した host で確認する（既存テストあり）。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
