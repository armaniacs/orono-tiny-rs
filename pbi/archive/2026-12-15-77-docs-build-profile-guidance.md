# PBI: README に推奨ビルド設定（LTO と、デバッグビルドでの依存クレートの最適化）を書く

## ユーザーストーリー
orono-tiny を組み込むアプリの開発者として、ビルド設定だけで得られる速度を知りたい。ライブラリの `Cargo.toml` の profile は利用者のビルドに反映されないので、自分で設定しない限り効果が出ないからだ。特にデバッグビルドでは、tract が最適化されずに 1 ページ約 9 秒かかり、OCR が壊れているように見える。

## ビジネス価値
- release に LTO を足すと、ページが約 5%、ロードが約 7% 短くなる（コード変更なし）。
- デバッグビルドで依存クレートだけ最適化すると、1 ページが約 9.0 s から約 1.1 s になり、開発中の確認が実用的になる。

## BDD受け入れシナリオ

```gherkin
Scenario: README に推奨設定と計測値がある
  When README の「性能を引き出すビルド設定」を読む
  Then release の lto と codegen-units の設定例と、計測値（ホストと条件つき）が書かれている
  And デバッグビルドで依存クレートだけ最適化する設定例と、計測値が書かれている
  And ライブラリ側の profile は利用者のビルドに反映されないことが書かれている

Scenario: 書かれた設定でビルドできる
  When README の設定例を使った利用側クレートで cargo build する
  Then ビルドが通る
```

## 受け入れ基準
- [x] README に節を追加する（設定例は次の 2 つ）
  - `[profile.release] lto = "fat"`、`codegen-units = 1`
  - `[profile.dev.package."*"] opt-level = 3`
- [x] 計測値は `docs/eval/2026-12-15-perf-round2-spike.md` の H8 を引用し、ホスト（Apple M1）と条件を書く。他の環境での効果は保証しないと書く
- [x] LTO によるビルド時間の増加（クリーンビルドで約 5.5 分）も書く
- [x] `docs/pdfukei-integration.md` の利用側の説明にも 1 文で参照を足す

## テスト戦略（t_wadaスタイル）

### 確認
- 設定例を `--config` で与えた `cargo build --example eval_bench` が通ることを手元で確かめる（コード変更がないので自動テストは追加しない）。

## 実装アプローチ
- 文章の追加だけ。設定値は計測した組み合わせから変えない。

## 見積もり
1 ストーリーポイント

## 技術的考慮事項
- 依存関係: なし
- ライブラリの `Cargo.toml` に `[profile.release]` を足しても、eval_bench や examples だけが速くなる。利用者には効かないので、本 PBI ではコードを変えない。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n -i "opt-level\|profile\|lto" README.md Cargo.toml
```

確認済み（2026-12-15）: README にも Cargo.toml にも、ビルド設定の記述はない。

## 実測結果（2026-12-15）
`docs/eval/2026-12-15-perf-round2-spike.md` の H8: LTO でページ中央値 451.8 → 427.9 ms（-5.3%）、ロード -6.7%、出力一致 10/10。dev ビルドの 1 ページは 9023 ms から、依存クレートを最適化すると 1137 ms になった。

## Definition of Done
- [x] README を更新し、main にマージされる
