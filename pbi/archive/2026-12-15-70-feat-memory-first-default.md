# PBI: 認識器の既定をメモリ優先（plan cache 容量 0）にする

## ユーザーストーリー
ライブラリ利用者として、既定設定のままでもメモリ消費を抑えたい。固定形状 plan のキャッシュは 1 個あたり約 20 MiB を常駐させ、ピーク RSS の大半を占めるからだ。

## ビジネス価値
- 既定設定のピーク RSS を大きく下げ、メモリの小さい環境や多重起動でも使いやすくする。
- 速度を優先したい利用者は `with_plan_cache_capacity(Some(32))` の 1 行で 0.2.0 の挙動に戻せる。

## BDD受け入れシナリオ

```gherkin
Scenario: 既定設定は固定形状 plan を作らない
  Given OronoConfig::default()
  When ページを認識する
  Then 認識は形状汎用 plan だけで行われる
  And 認識テキストは容量 32 のときと一致する（評価したページ）

Scenario: 速度優先に戻せる
  Given with_plan_cache_capacity(Some(32))
  When ページを認識する
  Then 0.2.0 と同じく固定形状 plan をキャッシュする
```

## 受け入れ基準
- [x] `plan_cache_capacity: None` の既定容量を 0 にする（公開 API の型・シグネチャは変えない）
- [x] `OronoConfig` の doc、ADR 0005、CHANGELOG に新しい既定と戻し方、速度への影響を書く
- [x] 旧既定と新既定の A/B を、軽いページ・密なページ・drill で記録する
- [x] 評価した全ページで認識テキストが一致する

## 実測結果

`docs/eval/2026-12-15-tuning-round.md` §9 に記録した。

- ピーク RSS: synthetic -60%、drill -47%、32 行 -12%、127 行 -17%
- ページ中央値: synthetic の cold で -3.5%、warm で +6%、drill で +20%、127 行で +39%
- 出力一致: 56/56 ページ、CER は変わらない

## 見積もり
2 ストーリーポイント

## 技術的考慮事項
- 依存関係: 66
- 横書きで 2 行以上をまとめて推論するとロジットが変わり得るため、出力が 0.2.0 と一致することは保証しない（ADR 0005）。

## Definition of Done
- [x] 評価記録と CHANGELOG に反映し、CI が通り main にマージされる
