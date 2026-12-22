# PBI: ページ準備の RGB コピーをなくし、寸法検証を単一境界に集約する（fix）

## ユーザーストーリー
大判ページを処理する運用者として、既に RGB8 のページをもう一度全画素コピーしてほしくない。準備のたびに最大約 403 MB の複写と、同じサイズ検証の繰り返しが走っている。

## 優先度
- 順位: 2 / 20（RICE 2.67）と 4 / 20（RICE 2.00）を統合（同一変更のため PBI-121 にまとめる）
- 根拠: ホットパスの確保量と検証の重複を同時に消せる。`holistic-code-improvement` 2026-12-23 ラウンド C1 + C2。

## BDD受け入れシナリオ

```gherkin
Scenario: RGB8 入力はコピーされない
  Given DynamicImage::ImageRgb8 のページ
  When ページを準備する
  Then 準備済みページのデータは入力バッファを指す（同じポインタ）

Scenario: 非 RGB8 入力は 1 回だけ変換される
  Given Luma8 のページ
  When ページを準備する
  Then RGB8 に 1 回変換され、従来と同じ画素列になる

Scenario: 寸法検証は境界で 1 回
  Given 上限内の寸法
  When PageDims を構築する
  Then 下流の準備関数はサイズを再検証せず、検証済み寸法を受け取る

Scenario: 上限超過は確保前に拒否される
  Given 上限を超える寸法
  When PageDims を構築する
  Then InputTooLarge が返り、画素変換は行われない
```

## 受け入れ基準
- [x] `PreparedPage<'a>` を `Cow<'a, [u8]>` にし、RGB8 は借用、他形式は 1 回だけ変換する
- [x] 準備関数の入口で `PageDims::checked` を 1 回だけ行い、`PreparedPage::from_dynamic(image, dims)` は再検証しない
- [x] `PageDims` は `recognize` / `detect` / `recognize_detected` の各入口で共有され、バッファ長検証は `from_data` に集約される
- [x] `RgbPage::validate` と `PreparedPage::from_rgb8` はテスト専用として明示する
- [x] 公開 API・出力・エラー順序は不変
- [x] 既存テストと新規のポインタ一致テストが通る

## テスト戦略
- 単体（page）: RGB8 の借用（ポインタ一致）、非 RGB8 の変換、寸法上限、バッファ長不一致。
- 回帰: detect / recognize / lib / pages の既存テスト一式。

## 見積もり
5 ストーリーポイント（C1 3 SP + C2 2 SP）。

## Definition of Done
- [x] 全 BDD シナリオがテストとして実装されパスする
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API・挙動は不変
- [x] CHANGELOG 更新
