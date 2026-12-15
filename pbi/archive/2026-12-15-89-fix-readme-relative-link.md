# PBI: README の計測記録への相対リンクを絶対 URL に揃える

## ユーザーストーリー
crates.io や docs.rs で README を読む利用者として、推奨ビルド設定から計測記録へのリンクが開けてほしい。リポジトリ外に配布される README では `docs/` の相対リンクが解決できないからだ。

## ビジネス価値
- パッケージページ上の README から計測根拠へ辿れるようにし、周囲のドキュメントリンクと形式を揃える。
- PBI-77 で追加した節の説明が公開面でも壊れないようにする。

## BDD受け入れシナリオ

```gherkin
Scenario: README の計測記録リンクが開ける
  Given crates.io に表示された README の「性能を引き出すビルド設定」節
  When 計測記録へのリンクを開く
  Then GitHub 上の docs/eval/2026-12-15-perf-round2-spike.md が表示される

Scenario: README のリンク形式が周囲と揃っている
  Given README の既存の docs へのリンク
  When 新しいリンクを確認する
  Then 既存と同じ github.com の絶対 URL 形式になっている
```

## 受け入れ基準
- [x] `docs/pbi-77-build-profile-guidance` ブランチの `README.md` 99 行目の相対リンクを、既存のリンクと同じ `https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-15-perf-round2-spike.md` 形式にする
- [x] 周囲の README のリンク形式（絶対 GitHub URL）と整合させる
- [x] Markdown の文字は SHIFT-JIS（CP932）で表現できる文字だけを使う
- [x] ドキュメントのみの変更で、ビルドやテストに影響しない

## テスト戦略（t_wadaスタイル）

### 確認
- リンク先 URL が GitHub 上で解決できることを確認する（ファイルは `main` に取り込み済みの既存ファイル）。
- PBI-77 のブランチを取り込む際に rebase して差分を確認する。

## 実装アプローチ
- **Red**: なし（ドキュメントのリンク修正）。
- **Green**: 相対リンクを絶対 URL に置き換える。
- **Refactor**: なし。

## 見積もり
1 ストーリーポイント

## 技術的考慮事項
- 依存関係: PBI-77（`docs/pbi-77-build-profile-guidance`、未マージのローカルブランチ）。
- PBI-77 が参照する `docs/eval/2026-12-15-perf-round2-spike.md` は既存の追跡ファイル。

## 実装者向け注記

### 現状コードの確認

```bash
git show docs/pbi-77-build-profile-guidance:README.md | grep -n "perf-round2-spike.md"
```

確認済み（2026-12-15）: `docs/pbi-77-build-profile-guidance` の `README.md:99` が `[docs/eval/2026-12-15-perf-round2-spike.md](docs/eval/2026-12-15-perf-round2-spike.md)` という相対リンクになっている。周囲の `docs/eval` へのリンクは `https://github.com/armaniacs/orono-tiny-rs/blob/main/...` の絶対 URL を使っている。

### 実装手順
1. `docs/pbi-77-build-profile-guidance` ブランチをチェックアウトするか、そのブランチ上で `README.md` の 99 行目を修正する。
2. 周囲のリンク形式と揃える。
3. 文字種チェックと差分確認を行い、コミットする。

### 落とし穴
- PBI-77 のブランチは base（`feat/pbi-71-op-profiler`）から分岐している。他のブランチと統合する際に README の行番号がずれるので、行番号ではなく文字列で検索して修正する。
- `docs/eval/2026-12-15-perf-round2-spike.md` のファイル名を変更しない。

## Definition of Done
- [x] README の相対リンクが絶対 URL に修正されている
- [x] PBI-77 の取り込み時にリンクが解決できる
- [x] CI が通り main にマージされる（PBI-77 と一緒でもよい）
