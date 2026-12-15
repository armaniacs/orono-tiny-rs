# PBI: redirect の相対 Location を解決する

## ユーザーストーリー
ライブラリ利用者として、CDN が相対 `Location` を返してもモデル取得が成功してほしい、なぜなら現在は `/path` か絶対 URL しか受け付けず、`foo.bin` や `../x` のような RFC で許される参照を拒否するから。

## ビジネス価値
- CDN の実装変更でダウンロードが壊れる将来リスクを下げる。
- ただし実 HF では未観測のため、優先度は Low の backlog とする。

## 優先度
- 順位: 5 / 6
- RICEスコア: 0.17（Reach=1 / Impact=1 / Confidence=50% / Effort=3 SP）
- 根拠: `download` feature 利用者かつ CDN が相対 Location を返した場合に限る防御的修正。実例が未観測で確信度が低く、実装に RFC 3986 の参照解決とホスト判定の再確認が必要なため、他候補より後ろに置く。実例が観測されるか、CDN 変更の予定が分かった時点で再開する。

## BDD受け入れシナリオ

```gherkin
Scenario: 相対パスが現在 URL に対して解決される
  Given 現在 URL https://huggingface.co/r/resolve/rev/a/f.bin
  And Location ../b/f.bin
  Then https://huggingface.co/r/resolve/b/f.bin に解決される

Scenario: スキーム相対はポリシーどおり扱う
  Given Location //cdn.example/x
  Then 現行方針（拒否）を維持するか、https 固定で許可するかが決まっている
```

## 受け入れ基準
- [ ] RFC 3986 の参照解決（少なくとも `..`, `.`, query）を実装または依存クレートで解決
- [ ] 解決後のホストに既存ポリシーを適用
- [ ] 既存の拒否テスト（`//`、scheme downgrade）の期待値を意図的に更新

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- MockServer が相対 Location を返し、取得できることを確認。

### 統合テスト
- 解決後の URL が許可ホスト判定を通ることを確認。

### 単体テスト
- `resolve_redirect` のテーブルテスト（`foo`, `./foo`, `../foo`, `?q`, `//host`）。

## 実装アプローチ
- **Red**: 相対 Location のテストを追加。
- **Green**: base path の正規化を実装。
- **Refactor**: 既存の絶対 URL 分岐と統合。

## 見積もり
3 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-52
- 自前実装するなら base path の正規化が必要。`url` クレート追加は依存増（純 Rust は維持できる）。
- 非機能要件: 解決後の scheme downgrade 禁止は維持する。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '279,303p' src/download.rs
```

確認済み（2026-12-13）: `resolve_redirect` は `location.starts_with('/')`（`//` を除く）か `http(s)://` のみ受け付け、それ以外は `unsupported Location form` で拒否する。

### 落とし穴
- 実 HF では未観測。まず実装せず、CDN が相対 Location を返した事例が出たときに着手する。
- `//host/path` を許可すると scheme が現在の scheme に引き継がれる。https 固定にするか拒否を維持するかを明示する。

## Definition of Done
- [ ] 全 BDD シナリオが自動テストとして実装されパスする
- [ ] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [ ] コードレビュー完了
- [ ] リファクタリング完了（グリーン後）
- [ ] ドキュメント更新済み
