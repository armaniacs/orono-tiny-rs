# PBI: RGB ページから行 crop を直接サンプリングし、全ページのグレースケール変換を廃止する

## ユーザーストーリー
高解像度スキャンページを処理する利用者として、`recognize` / `recognize_detected` の認識時にページ全体のグレースケール配列を確保してほしくない。最大 134 Mpixel のページでは約 134 MB の余分なバッファと全画素走査が発生し、ピークメモリと処理時間を押し上げるからだ。

## ビジネス価値
- 最大で約 134 MB（`MAX_INPUT_PIXELS` = 2^27 の u8 1 ページ分）の一時バッファを削減する。
- 行が少ないページでも発生していた全画素グレースケール変換パスをなくし、認識前処理を「行 crop の画素数」に比例させる。
- 出力は従来とビット一致を保ち、公開 API は変更しない。

## 優先度
- 順位: 1 / 12
- RICEスコア: 3.00（Reach=5 / Impact=2 / Confidence=0.9 / Effort=3 SP）
- 根拠: 全認識呼び出しに効く確実な省資源・高速化で、出力不変の縦切りとしてテスト可能。

## BDD受け入れシナリオ

```gherkin
Scenario: RGB ページからの行 crop が従来のグレー変換経路とビット一致する
  Given 任意の RGB8 ページと向き・quad がある
  When rectify_line が RGB から直接 crop を生成する
  Then crop の各 f32 値は、従来どおりページ全体を BT.601 グレー化してからバイリニア補間した値とビット一致する

Scenario: 画面外を参照する画素は従来どおり白として扱われる
  Given ページ境界をまたぐ quad がある
  When RGB から直接 crop を生成する
  Then 範囲外の 4 近傍は 255（白）として補間され、従来の結果と一致する

Scenario: 大きなページでもページ全体のグレー配列を確保せず認識が完了する
  Given 上限内の大きな RGB8 ページと有効な行がある
  When recognize_detected を実行する
  Then ページ全体のグレースケール Vec を割り当てずに認識が完了し、結果は従来と一致する
```

## 受け入れ基準
- [x] 本番経路から `rectify::to_gray(page.data)`（`src/recognize/mod.rs:590`）が除去され、行 crop は RGB8 ページの 4 近傍から BT.601 グレーを計算して補間する
- [x] 近傍画素ごとに旧 `to_gray` と同じ 15-bit 固定小数点式で丸めてから補間する（RGB 平均→グレー化の順に変えない）
- [x] `near_tie` / `bilinear_fixed` の丸め規則、範囲外 255、`MAX_LONG_SIDE`、退化 quad 判定は変更しない
- [x] 新旧経路のビット一致を、ランダム quad・回転・境界・スケール違いの表駆動テストで固定する
- [x] 既存のゴールデン・CTC 等価・実モデル e2e・公開 API 契約テストがすべて同じ結果で通る
- [x] 公開 API とエラー挙動は変更しない
- [x] 計測基盤で代表ページの認識時間とピーク RSS を前後比較し、結果を `docs/eval/` に記録する

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 既存の実モデル e2e（`tests/e2e_real_models.rs`、`#[ignore]`）で認識テキストが不変であることを確認する。
- モック backend の `recognize_detected` 統合テストで、RGB ページから直接 crop してもテキスト・信頼度が変わらないことを確認する。

### 統合テスト
- `recognize_lines` / `recognize_lines_on_rgb` 経由で向き・バケット違いの結果が従来と一致することを確認する。

### 単体テスト
- `rectify` モジュールに旧実装（全画素 `to_gray` → `bilinear_fixed`）の参照関数をテスト用に残し、新 RGB 直接補間とビット一致することを、`to_gray` を残す場合は `cfg(test)` の参照実装として比較する。
- 境界・`near_tie`・回転 quad・白黒/任意 RGB のテストケースを追加する。
- 既存の `rectify` テストのうちグレー配列を直接渡しているものは RGB フィクスチャへ移行するか、テスト専用ヘルパ経由にする。

## 実装アプローチ
- **Red**: `rectify_line_rgb`（仮称）と参照実装のビット一致テストを先に書いて失敗を確認する。
- **Green**: `bilinear_fixed_rgb` を実装し、`recognize_lines_on_rgb_with_options` から `to_gray` を除去して配線する。
- **Refactor**: 不要になった `to_gray` と関連テストヘルパを整理し、ドキュメントコメントを更新する。

## 見積もり
3 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。
- 非機能要件: 省資源・高速性。ビット一致が必須で、近似は不可。
- テーマ2（letterbox ストリーミング）、テーマ4（ページ準備の単一化）とは独立に実装可能。ただし同じ `src/recognize/` を触るため並列実装時はコンフリクトに注意。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "to_gray\|bilinear_fixed\|fn rectify_line" src/recognize/mod.rs src/recognize/rectify.rs
```

確認済み（2026-12-17）: 未実装。
- `src/recognize/mod.rs:590` で `let gray = rectify::to_gray(page.data);` を実行し、`:598` で各 line の `rectify::rectify_line(&gray, ...)` に渡している。
- `src/recognize/rectify.rs:29-38` の `to_gray` が全画素を `((9798*r + 19235*g + 3735*b + 16384) >> 15)` で `u8` 化する。
- `src/recognize/rectify.rs:160-180` の `bilinear_fixed` がグレー配列の 4 近傍を 5-bit 固定小数点で補間し、範囲外は 255 を返す。
- `rectify_line` は `src/recognize/rectify.rs:222-284`。`crop_frames` / `is_degenerate` はバッファを確保しない。

### 実装手順
1. テスト用に旧経路（`to_gray` + グレー `bilinear_fixed`）の参照関数を用意し、RGB 直接補間との比較テストを追加する（Red）。
2. `bilinear_fixed_rgb` を追加し、範囲外は 255、範囲内は各近傍を `to_gray` と同一式で `u32` グレーへ変換してから既存と同じ重み・丸めで合成する。
3. `rectify_line` の本番入口を RGB8 スライス（`&[u8]`, width, height）に変更し、`is_degenerate` / `crop_frames` / `projective_map` の挙動は変えない。
4. `recognize_lines_on_rgb_with_options` から `to_gray` 呼び出しと `gray` 変数を削除し、`page.data` を直接渡す。
5. 既存のテストと計測を実行し、結果とピーク RSS を記録する。

### 落とし穴
- グレー化の順序を逆にしてはいけない。旧経路は各画素を `u8` に丸めてから 4 点をバイリニア補間する。新経路も近傍 4 点それぞれを同じ式で丸めた値に対して同じ補間を行えばビット一致する。RGB のまま補間してからグレー化すると値がずれる。
- 範囲外（負値・幅/高さ以上）は旧 `bilinear_fixed` と同じく 255 を返す。`0` にしない。
- `bilinear_fixed` の `sx`/`sy` は 5-bit 固定小数点（`>> 5`, `& 31`）。`rectify_line` の `round_half_even(xx) as i64` も変えない。
- `to_gray` の既存単体テスト（`src/recognize/rectify.rs:294-300`）を残す場合は `#[cfg(test)]` に置くか、参照関数と一緒に扱う。誤って本番から未使用警告を出さない。
- `recognize_lines_with_budget` 側は既に `to_rgb8()` してから `recognize_lines_on_rgb_with_options` を呼ぶため、追加の変換を増やさない。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] 本番経路から全ページグレー変換が消えている
- [x] 既存テスト・必須チェック（fmt / clippy / test / no-default-features / doc）が通る
- [x] 計測結果（時間・ピーク RSS）が `docs/eval/` に記録されている
- [x] コードレビュー完了
- [x] ドキュメント（CHANGELOG など）更新済み
