# PBI: `RgbPage` を中立モジュールへ移し、検証済みページ生成を単一化する

## ユーザーストーリー
保守担当者として、ページ画像の検証と RGB 変換の手順を 1 か所にまとめ、検出・認識の境界を整理してほしい。現在 `RgbPage` は検出モジュールにあり、`check_input_size` → `to_rgb8()` → `RgbPage::new` の準備手順が複数入口に重複していて、将来の呼び出し追加時に検証漏れや型の依存方向の歪みを招くからだ。

## ビジネス価値
- ページ準備の不変条件（サイズ上限・RGB8 バッファ長・0 寸法扱い）を型と単一の生成関数で保証する。
- `recognize` が検出モジュールの内部型に依存する境界の歪みを解消し、変更影響を局所化する。
- 公開 API の挙動・エラー順序・出力は変更しない。

## 優先度
- 順位: 8 / 12
- RICEスコア: 1.20（Reach=3 / Impact=1 / Confidence=0.8 / Effort=2 SP）
- 根拠: 既存レビュー（`plans/2026-12-16-1843-review-39a8241.md`）の未解消 Medium 指摘。内部構造の整理で、既存の順序回帰テストで安全性を確認できる。

## BDD受け入れシナリオ

```gherkin
Scenario: 3 つの入口が同じ準備契約でページを受け取る
  Given 上限内の RGB8 ページ画像がある
  When recognize / detect / recognize_detected をそれぞれ実行する
  Then どの入口でも同じ検証済みページ表現を経由し、従来と同じ結果を返す

Scenario: 上限超過画像はどの入口でも確保前に InputTooLarge で拒否される
  Given 上限を超える寸法の画像がある
  When 各 API を実行する
  Then どの入口でも RGB8 変換の大きな確保前に InputTooLarge が返る

Scenario: 検証済みページ型は不正なバッファ長を保持できない
  Given 幅・高さとバッファ長が一致しないデータがある
  When 検証済みページを構築しようとする
  Then 構築はエラーになり、下流の検出・認識処理は不正ページを受け取らない
```

## 受け入れ基準
- [ ] `RgbPage`（または所有型 `PreparedPage`）を中立モジュール（例: `src/page.rs`）へ移動するか、検証済みページ型をそこへ定義し、`recognize` が `detect` モジュールの内部型を直接参照しない構造にする
- [ ] `DynamicImage` から検証込みで RGB8 ページを構築する単一の生成関数（`check_input_size` → `to_rgb8()` → 長さ不変条件確認）を用意し、重複する準備手順をそれに寄せる
- [ ] 検証済みページを受け取る内部境界では `validate()` の再実行に頼らず、型の不変条件（長さ = width×height×3、上限内）が保たれていることを保証する
- [ ] `recognize_shared` / `detect` / `recognize_detected_shared` の既存のエラー順序・0 寸法時の早期 return・空行処理を変更しない
- [ ] `to_rgb8()` の回数を増やさない（特に `recognize_shared` は 1 回のまま）
- [ ] 既存の入力上限・バッファ長・エラー順序テストと、`RgbPage::validate` 相当のテストを移行・維持する
- [ ] 公開 API と出力は変更しない

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- モック backend を使った `recognize` / `detect` / `recognize_detected` の既存テストで、結果とエラー順序が変わらないことを確認する。

### 統合テスト
- `src/lib.rs` のエラー順序固定テスト（空結果・語彙エラー・上限超過）とあわせて、3 入口が検証済みページ生成関数を通ることを確認する。
- `tests/public_api.rs` と doc test で公開契約が不変であることを確認する。

### 単体テスト
- 新しい生成関数の境界テスト：0 寸法、上限ちょうど、上限 +1、長さ不整合（テスト用内部 API で不正長を構築しようとした場合の拒否）、バッファ長一致。
- `src/detect/mod.rs` の既存 `rgb_page_validation_checks_length_and_size_limits` を移行先に合わせて更新する。

## 実装アプローチ
- **Red**: 新しい検証済みページ型/生成関数の契約テストを先に書く（0 寸法・上限・長さ不変条件）。
- **Green**: `src/page.rs` を追加して `RgbPage` と検証済み構築を移し、`detect` / `recognize` / `lib` の入口を配線する。
- **Refactor**: 重複していた `check_input_size` + `to_rgb8` + `RgbPage::new` を単一関数へ集約し、不要な再検証を整理する。

## 見積もり
2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-100（RGB 直接 crop）と同じ `src/recognize/` を触る。どちらを先に完了してもよいが、並列実装ではなく順次を推奨。
- `DynamicImage::to_rgb8()` は RGB8 入力でもコピーを返す既存仕様。この PBI では変換回数を減らさない（1 回のまま）ことを保証する。
- `PreparedPage` が `ImageBuffer<Rgb<u8>, Vec<u8>>` を所有し、`as_rgb_page() -> RgbPage<'_>` を返す設計にすると、ライフタイム境界と検証が明確になる。
- 0 寸法画像は検出・認識とも空結果を返す既存契約。`check_input_size` は 0 寸法を通すため、準備関数と各入口の早期 return の順序を壊さない。
- `recognize_detected_shared` は「空行 → 語彙チェック → サイズ検証 → 行検証 → ルビ除外 → RGB 変換」の順序を維持する必要がある。準備関数を呼ぶ位置をここで変えない。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "struct RgbPage\|impl<'a> RgbPage\|check_input_size\|to_rgb8()" src/detect/mod.rs src/recognize/mod.rs src/lib.rs
grep -n "RgbPage" -n src -r
```

確認済み（2026-12-17）: 未実装。
- `src/detect/mod.rs:48-84` に `RgbPage<'a>` と `new` / `validate` がある。
- 準備手順の重複: `src/detect/mod.rs:92-99`（`detect_lines`）、`src/lib.rs:382-397`（`recognize_shared`）、`src/recognize/mod.rs:541-562`（`recognize_lines_with_budget`）で、それぞれ `check_input_size` → `to_rgb8()` → `RgbPage::new` 相当を行う。
- `src/recognize/mod.rs:565-578` の `recognize_lines_on_rgb_with_options` は入口で `page.validate()` と `validate_lines` を再実行する。
- 既存レビュー `plans/2026-12-16-1843-review-39a8241.md` の未修正 Medium 指摘に対応する。

### 実装手順
1. `src/page.rs` に所有型 `PreparedPage` と借用ビュー `RgbPage<'_>`（既存名を維持）、検証込み生成関数を定義し、境界テストを追加する。
2. `lib.rs` のモジュール宣言に `mod page;` を追加し、`detect` / `recognize` / `lib` の参照を移す。
3. `detect_lines` / `recognize_lines_with_budget` / `recognize_shared` の準備手順を新しい生成関数に置き換える。ただし各入口のエラー順序を保つため、必要なら生成タイミングを入口ごとに調整する。
4. 既存の `RgbPage` テストを移行し、`detect/mod.rs` から古い型定義を削除する。
5. 全 feature のチェックとテストを実行する。

### 落とし穴
- **エラー順序を変えない**。`recognize_shared` は検出後の空判定が語彙チェックより先、`recognize_detected_shared` は空行 → 語彙チェック → サイズ検証の順（`src/lib.rs` の既存回帰テストで固定）。生成関数を呼ぶ位置を誤ると順序が入れ替わる。
- `recognize_lines_with_budget` は `validate_lines` とルビ除外を RGB 変換より前に実行し、全行がルビ除外で空なら RGB を確保せず返す。この順序を保つ。準備関数の呼び出しを前へ移動しない。
- `RgbPage::validate` を完全に消すとテスト用モックや将来の内部呼び出しで不正ページを渡せなくなるか確認する。型で保証しつつ、デバッグ用の検証は残してよいが本番コストを増やさない。
- 0 寸法ページで `to_rgb8` を呼ぶと空バッファになる。既存の早期 return 条件（detect_lines / detect_lines_on_rgb / recognize_shared / recognize_detected_shared）を変えない。
- PBI-100 で `rectify_line` の引数が RGB スライスに変わる場合、`PreparedPage` から `&[u8]` を渡す配線を合わせる。

## Definition of Done
- [ ] 全 BDD シナリオが自動テストとして実装されパスする
- [ ] `RgbPage` が中立モジュールに移り、3 入口の準備手順が単一生成関数経由になっている
- [ ] 既存のエラー順序・入力上限・出力不変テストと必須チェックが通る
- [ ] 公開 API は不変
- [ ] コードレビュー完了
- [ ] ドキュメント（コメント / CHANGELOG 必要時）更新済み
