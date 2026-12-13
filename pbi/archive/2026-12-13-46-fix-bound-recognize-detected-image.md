# PBI: recognize_detected に画像サイズ上限を適用

## ユーザーストーリー
ライブラリ利用者として、`recognize_detected` に巨大画像と行リストを渡しても、数 GB の確保で abort せず `OronoError::InputTooLarge` が返ってほしい、なぜなら行リストは予算で守られているのに画像だけが未検査で、信頼できない入力を渡せる公開 API だから。

## ビジネス価値
- `detect` / `recognize` で塞いだ allocation abort 経路を、同じ公開 API 面で塞げる。
- 上限は `MAX_INPUT_SIDE` / `MAX_INPUT_PIXELS` を共有するため、新しい設定項目が増えない。

## BDD受け入れシナリオ

```gherkin
Scenario: 上限内の通常頁は従来どおり認識される
  Given 300x300 の頁と127行の DetectedLine
  When recognize_detected を呼ぶ
  Then 従来と同一の TextLine が入力順で返る

Scenario: 極端に細長い画像は RGB 変換前に拒否される
  Given 1x70000 の Luma8 画像
  And 1行の DetectedLine
  When recognize_detected を呼ぶ
  Then OronoError::InputTooLarge が返る
  And バックエンドは呼ばれない

Scenario: 行リストが空なら画像サイズに関係なく空を返す
  Given 1x70000 の画像と空の行リスト
  When recognize_detected を呼ぶ
  Then Ok(vec![]) が返る
```

## 受け入れ基準
- [x] `check_input_size` が `image.to_rgb8()` より前に実行される
- [x] 上限値は `detect` と同一の定数（65535 px / 2^27 pixels）
- [x] 境界値（ちょうど上限、+1）のテストがある
- [x] `InputTooLarge` と `BudgetExceeded` のどちらが先に返るかが rustdoc に書かれている
- [x] 0x0 画像の既存挙動が変わらない（空テキスト行を返すテストを追加）

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 実モデル不要。`RecordingBackend { fail: true }` を使い、`1 x (MAX_INPUT_SIDE + 1)` の Luma8 画像（約 70 KB）で `InputTooLarge` を確認する。

### 統合テスト
- `tests/public_api.rs` で `OronoError::InputTooLarge` の Display に幅・高さ・上限が含まれることを確認する。

### 単体テスト
- 既存の `input_size_check_boundaries` と同じ境界テーブルを recognize 側からも通す。
- 行が空の早期 return がサイズ検査より先であることを固定する。

## 実装アプローチ
- **Outside-In**: `recognize_detected` の境界テスト（Red）→ `check_input_size` の呼び出し（Green）。
- **Red-Green-Refactor**。

## 見積もり
2 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-32（`check_input_size` と定数、実装済み）
- テスタビリティ: `DynamicImage::ImageLuma8(GrayImage::new(1, MAX_INPUT_SIDE + 1))` は約 70 KB で作れる。
- 非機能要件: 変換は 3 B/pixel（RGB8）+ 1 B/pixel（gray）。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "check_input_size\|to_rgb8" src/detect/mod.rs src/recognize/mod.rs
```

確認済み（2026-12-13）: `check_input_size` は `src/detect/mod.rs:36` にあり `detect_lines` からのみ呼ばれる。`src/recognize/mod.rs:294` の `rectify::to_gray(image.to_rgb8().as_raw())` にはサイズ検査がない。

### 実装手順
1. `src/recognize/mod.rs` のテストで 1x70000 の画像と 1 行を渡し `InputTooLarge` を期待する（Red）。
2. 行が空の早期 return の後、`let (width, height) = ...` の直後に `crate::detect::check_input_size(image.width(), image.height())?;` を追加（Green）。
3. 既存の 0 次元分岐と衝突しないことを確認する。

### 落とし穴
- 行が空の場合は現状どおり早期 return を維持する（画像変換しない）。
- `detect` 側は 0x0 を空結果として返す。`check_input_size(0, 0)` は Ok なので矛盾しない。
- `InputTooLarge` は `BudgetExceeded` より前に返る（画像全体の変換が先）。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
