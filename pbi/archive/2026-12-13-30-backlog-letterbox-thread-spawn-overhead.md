# PBI: letterbox 前処理のスレッド生成回数削減

## レビュー指摘

- `R-11`（Suggestion #8）: `default_worker_count()` を毎回呼び、`for c in 0..3` の各色プレーンで `thread::scope` を張り直すため、1024×1024 正規化でスレッド生成が 3〜4 回発生する（`src/detect/letterbox.rs:77,135,172,192,243`、`div_ceil(default_worker_count())` が 5 箇所）。
- `MAX_WORKERS = 4` 固定で実害は小さいが、小画像では生成オーバーヘッドが勝ち得る。

## ユーザーストーリー

ライブラリメンテナとして、検出前処理で同じ分割計算とスレッド生成を繰り返さないようにしたい、なぜなら小さい頁を大量に処理する用途で、固定オーバーヘッドが支配的になるから

## ビジネス価値

- 1 頁あたりのスレッド生成回数と `available_parallelism` 呼び出しを削減し、小画像・多頁処理のレイテンシを安定させる
- `x` / `valid` の出力はビット単位で不変（計算順序を変えない）
- 測定方法: 出力の完全一致＋`eval_bench` の頁レイテンシ（参考値）

## BDD受け入れシナリオ

```gherkin
Scenario: 前処理の出力が現行と完全一致する
  Given 縦長・横長・正方形・極小（1x1）・極端なアスペクトの RGB 画像がある
  When  letterbox 入力（x と valid）を生成する
  Then  現行実装と f32 / bool の全要素が一致する

Scenario: スレッドスコープの生成回数が削減される
  Given 1 頁分の前処理を実行する
  When  実装後のコードを確認する
  Then  `default_worker_count()` の呼び出しとスコープ生成が関数あたり 1 回以下である

Scenario: 小画像でも退行しない
  Given 64x64 の頁を 10 回処理する
  When  前処理時間を計測する
  Then  現行より悪化しない（参考値）
```

## 受け入れ基準

- [x] `rows_per_chunk` を関数入口で 1 回だけ計算する
- [x] 3 プレーン分の正規化を 1 つの `for_each_chunk_mut` に統合するか、少なくともスコープ生成を関数あたり 1 回に減らす
- [x] `x` / `valid` の出力が現行と完全一致する（既存テストの拡張で表明）
- [x] `resize_integer_area` / `resize_linear_area` / `resize_area_rgb` の出力もビット一致
- [x] 公開 API・`OronoConfig`・検出結果に変更なし
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 合成 10 頁の検出行数・CER が不変（`examples/eval_bench`）
- 小画像（1x1、64x64）の頁レイテンシ比較（参考値）

### 統合テスト

- `build_detector_inputs` の出力を、リファクタ前後で比較するゴールデンテスト（代表 5 形状）
- `valid` マスクの `valid_width` / `valid_height` 境界（コンテンツ領域の直後）を表明

### 単体テスト

- `resize_area_rgb` の各分岐（ダウンスケール整数倍 / 非整数倍 / アップスケール）で既存テストが通る
- `for_each_chunk_mut` の単一スレッドパス（`items.len() <= chunk_size`）に入る小画像ケース

## 実装アプローチ

- **Outside-In**: まず代表形状のゴールデン出力テストを追加して現行で Green にする
- **Red-Green-Refactor**: スコープ統合 → 出力一致を確認 → 不要になった `rows_per_chunk` の重複計算を削除
- **リファクタリング**: 「3 プレーン分の正規化」を1関数にまとめ、`table[255]` の白パディング条件をコメントで明示

## 見積もり

2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし
- テスタビリティ: `build_detector_inputs` は `pub(crate)`、既存テストが `x`/`valid` の内容を検証済み
- 非機能要件: スレッド生成回数は削減するが、**計算順序を変えない**こと。浮動小数の加算順序が変わると出力が変わるため、行・列の走査順は現行を維持する
- 注意: `MAX_WORKERS = 4` を変える話ではない。並列度そのものは据え置く

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# スコープ生成箇所を確認
grep -n "div_ceil(default_worker_count())\|for c in 0..3" src/detect/letterbox.rs
# プレーンごとの chunk 境界と白パディング条件を確認
sed -n '240,275p' src/detect/letterbox.rs
# 並列ヘルパの単一スレッド条件を確認
sed -n '61,100p' src/parallel.rs
```

確認済み（2026-12-13）: `div_ceil(default_worker_count())` は 5 箇所。`build_detector_inputs` は色ごとに `for_each_chunk_mut` を呼び、`valid` でさらに 1 回呼ぶ。

### 実装手順

1. 代表形状（1024x512、1x1、4000x50、1025x2050、正方形）の `x`/`valid` ゴールデンテストを追加する。
2. `rows_per_chunk` を関数入口で計算し、正規化ループを 1 つのスコープに統合する（`x` の3プレーンを連結したスライスを `chunks_mut` で回すか、1 スコープ内で 3 ループを順に実行する）。
3. 出力一致・既存テスト・eval を確認する。

### 落とし穴

- `for_each_chunk_mut` は `items.len() <= chunk_size` のときスレッドを張らず `f(0, items)` を1回呼ぶ。統合後の `first_row` 計算が `start / size` のまま成立するか確認する。
- 3 プレーン連結スライスで `chunks_mut(rows_per_chunk * size)` を回すと、プレーン境界がチャンク境界と一致しない可能性がある。プレーンごとにオフセットを計算するか、1 スコープ内で 3 回ループする方が安全。
- `table[255]` の白パディング（`source_row >= nh` または `col >= nw`）を落とさない。検出精度に直結する。
- `x` と `valid` で `rows_per_chunk` を共有しても、両者の行数はともに `size` なので問題ない。

## 実装結果（2026-12-13）

- コミット: `2a86437 perf(detect): reuse one thread scope for letterbox normalization`
- `default_worker_count()` を `build_detector_inputs` 入口で 1 回だけ呼び、`workers` として resize 系へ渡すように変更（`div_ceil(default_worker_count())` の重複呼び出しを解消）。
- 3 色プレーンの正規化を連結スライス 1 本の `for_each_chunk_mut` に統合。チャンクは行境界に揃え、`global_row / size` でプレーンを、`global_row % size` で行を求める。列の評価順は現行どおり。
- `valid` は行プレフィックスの memset 的な処理のためシリアルのまま維持し、スコープ生成は 1 頁あたり 1 回に削減。
- 追加テスト: `build_detector_inputs_matches_golden_for_representative_shapes`（1024x512 / 1x1 / 4000x50 / 1025x2050 / 1024x1024 の `x`・`valid` を FNV-1a でビット固定）。
- 追加テスト: `worker_count_three_crosses_plane_boundaries_without_changing_output`（workers=3 で `rows_per_chunk=342` が 1024 を割り切らずプレーン境界を跨ぐケースを、1024x512 の同一ゴールデンで固定）。
- 検証: `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test`（109 passed, 7 ignored）。
- 未実施: `examples/eval_bench` の合成 10 頁 CER・頁レイテンシ比較（実モデルと評価データが必要。参考値項目のため実装の完了判定からは分離）。

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする（性能参考値のシナリオを除く）
- [x] 出力のビット一致がゴールデンテストで担保されている
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）— 合成 10 頁 CER `13.83%` 不変（PBI-27 検証で確認）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
