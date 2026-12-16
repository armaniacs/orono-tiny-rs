# PBI: ページ画像の RGB 変換を検出・認識で共有し、1 回の変換で通す

## ユーザーストーリー
大きなページ画像を `OronoOcr::recognize` / `recognize_shared` で処理するライブラリ利用者として、ページ全体の RGB 変換を1回だけで済ませてほしい。現在 `recognize_shared` は検出と認識の2段階でそれぞれ `DynamicImage::to_rgb8()` を呼び、フルページの RGB8 バッファを余分に1回確保しているからだ。

## ビジネス価値
- 1 ページあたりフルページ RGB8 の複製を1回分（最大 134 Mpixel で約 403 MB 相当）減らし、フルページ変換の回数と総確保量を削減する（ピーク時の同時保持量は従来と同程度）。
- 「ページ画像を準備する」「検出する」「認識する」の境界を内部型で明示し、変換の重複が再発しないようにする。
- 公開 API と既存の出力・エラー順序・制限値は変えない。

## 優先度
- 順位: 2 / 3
- RICEスコア: 1.33（Reach=5 / Impact=1 / Confidence=0.8 / Effort=3 SP）
- 根拠: すべての `recognize` 呼び出しのホットパスに効く。既存の出力一致テストで挙動不変を固定できる。

## BDD受け入れシナリオ

```gherkin
Scenario: 合成 API はページを1回だけ RGB に変換して検出と認識を通す
  Given RGB8 のページ画像がある
  When recognize_shared を呼ぶ
  Then 結果は detect_shared の結果に対する recognize_detected_shared と一致する

Scenario: 入力制限とエラー順序は変わらない
  Given 上限を超える画像または行を含む入力がある
  When recognize_shared / recognize_detected を呼ぶ
  Then 従来どおり InputTooLarge / 行列検証エラー / BudgetExceeded が同じ順序で返る
```

## 受け入れ基準
- [x] `detect` に内部的に RGB8 ページを表す `RgbPage` 型を導入し、検出処理を `detect_lines_on_rgb` に分離する
- [x] `recognize` に `recognize_lines_on_rgb` を追加し、RGB8 バッファから直接グレースケール化する
- [x] `OronoOcr::recognize_shared` は上限検証と `to_rgb8()` を1回だけ行い、検出と認識で同じバッファを共有する
- [x] `detect_shared` / `recognize_detected_shared` の単独呼び出しは従来どおり1回変換で動作し、公開 API の型・シグネチャは変更しない
- [x] 0 サイズ画像・空行リスト・語彙未ロード・上限超過の既存挙動とエラー順序を維持する
- [x] `recognize_shared` と2段階 API の出力一致テストを追加する
- [x] 既存の全テストと必須チェックが通る

## テスト戦略（t_wadaスタイル）

### 単体テスト
- 既存のモックバックエンドで `recognize_shared(image)` と `detect_shared(image)` + `recognize_detected_shared(image, lines)` の結果が一致することを確認する。
- `RgbPage` 経由の検出・認識が従来のテスト（合成 10 頁、退化 quad、予算超過、ルビ除外、バッチ形状）と同じ結果になることを既存テストで確認する。

### 統合・境界
- 0×0 画像、上限超過画像、空の行リスト、語彙未ロードの既存テストを維持し、`cargo test` / `cargo test --features ort --lib pages::` などで確認する。

## 実装アプローチ
- **Red**: `recognize_shared` と2段階 API の比較テストを追加する。
- **Green**: `RgbPage` と `*_on_rgb` 内部関数を抽出し、`recognize_shared` を1回変換の経路へ置き換える。
- **Refactor**: 既存の `recognize_lines_with_budget` はテスト用の画像入口として残し、内部で `RgbPage` 経路を呼ぶ形に整理する。

## 見積もり
3 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし（PBI-98 と `src/lib.rs` を共有するため PBI-97 を先に実施）。
- `image.to_rgb8()` は RGB8 入力でもコピーを作るため、合成経路で1回に減らす効果がある。
- `check_input_size` は変換前に呼び、既存のエラー優先順位を維持する。
- `recognize_lines_on_rgb_with_options` は公開せず crate 内に閉じる。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "to_rgb8\|recognize_shared\|recognize_lines_on_rgb" src/lib.rs src/detect/mod.rs src/recognize/mod.rs
```

確認済み（2026-12-16）: 変更前は `src/detect/mod.rs:60` と `src/recognize/mod.rs:527` に `to_rgb8` があり、`src/lib.rs:374-377` の `recognize_shared` が両者を順に呼んでいた。本 PBI で共有経路へ置き換え済み。

### 実装手順
1. `detect::RgbPage` と `detect_lines_on_rgb` を追加し、既存 `detect_lines` は変換後に呼ぶだけにする。
2. `recognize::recognize_lines_on_rgb` を追加し、既存の画像入口は変換後に内部関数を呼ぶ。
3. `OronoOcr::recognize_shared` を1回の `to_rgb8()` で両段階を通すようにする。
4. 2段階 API との出力一致テストと全 feature テストを実行する。

### 落とし穴
- `recognize_shared` で語彙未ロードのエラーを検出より先に返さない（従来は検出後、検出結果が空なら空を返す）。
- 0 サイズ画像では従来どおり空結果を返し、`to_rgb8` を呼ばない。

## Definition of Done
- [x] 全 BDD シナリオが自動テストで固定されパスする
- [x] 合成経路でページ RGB 変換が1回になっている
- [x] 既存の公開 API・出力・エラー順序が維持されている
- [x] 必須チェックと feature 組み合わせが通る
- [x] コードレビュー完了
- [x] ドキュメント（CHANGELOG）更新済み
