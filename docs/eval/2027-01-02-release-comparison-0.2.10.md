# v0.2.10 リリース比較（2027-01-02）

## 対象

- **v0.2.10**: 2027-01-02 の検出器グラフ融合と CTC argmax NEON 化を適用したビルド
- **基準バージョン**: v0.2.9（`eval-local/release_v0.2.10/bin/eval_bench_v0.2.9`）

v0.2.10 の主な変更は、検出器の expand 活性化 (`MoveAxis` + bias + ReLU)、local-FFN の
LayerNorm affine (`Add(Mul(x, scale), bias)`)、末尾軸ブロードキャストのマスク選択
(`Iff`) をそれぞれ 1 パスの融合演算へ置き換えた点と、CTC デコードの argmax を
NEON 化した点です。公開 API と既定の純 Rust ビルドは変更していません。

## 計測条件

- ホスト: Apple M1（macOS / Darwin arm64、8 コア、16 GiB）
- ビルド: 両者とも既定 feature `tract`、既定 release profile（LTO なし）
- モデル: ローカルの `orono-tiny-models/`（公式 4 ファイル）
- データセット: `eval-local/` 配下（git 管理外）
  - `synthetic`: 5 カテゴリ × 2 ページ（10 ページ）。`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set`: 32 行 × 10 ページ。`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set127_10`: 127 行 × 10 ページ。`warmup 1 / runs 1 / 3 rounds`
  - `drill/kokugo`: 16 ページ。正解 `.txt` が画像と無関係なダミーのため CER には使わず、出力一致のみ確認（`warmup 0 / runs 1 / 1 round`）
- 計測方法: `scripts/bench_ab.py` による interleaved A/B。表の値は 3 ラウンドの中央値（drill は 1 ラウンド）。ピーク RSS は `/usr/bin/time -l` の maximum resident set size（プロセス全体）
- 時間差の表記: `v0.2.9 → v0.2.10` と、`v0.2.9` を基準にした変化率 `(v0.2.10 - v0.2.9) / v0.2.9 × 100`

## 結果

| データセット | Load (ms) | Page median (ms) | Page p95 (ms) | Detect median (ms) | Recognize median (ms) | Peak RSS (MiB) | Mean CER | 出力一致 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| synthetic | 294.3 → 300.5 (+2.1%) | 310.8 → 282.5 (-9.1%) | 350.1 → 312.0 (-10.9%) | 230.5 → 200.1 (-13.2%) | 79.4 → 77.1 (-3.0%) | 310.1 → 308.5 (-0.5%) | 0.1383 → 0.1383 | 10/10 |
| long_lines/set (32 行) | 302.9 → 311.0 (+2.7%) | 304.5 → 271.0 (-11.0%) | 322.5 → 272.8 (-15.4%) | 227.4 → 196.5 (-13.6%) | 76.6 → 74.7 (-2.4%) | 391.4 → 385.7 (-1.4%) | 0.0000 → 0.0000 | 10/10 |
| long_lines/set127_10 (127 行) | 306.5 → 312.9 (+2.1%) | 553.6 → 520.0 (-6.1%) | 572.3 → 566.9 (-1.0%) | 235.1 → 202.7 (-13.8%) | 318.3 → 312.4 (-1.8%) | 403.3 → 401.2 (-0.5%) | 0.7489 → 0.7489 | 10/10 |
| drill/kokugo（参考・1 ラウンド） | 298.4 → 308.9 (+3.5%) | 789.9 → 733.9 (-7.1%) | 1388.5 → 1334.0 (-3.9%) | 230.1 → 197.1 (-14.3%) | 561.5 → 537.1 (-4.3%) | 596.6 → 576.0 (-3.5%) | 5.2049 → 5.2049 | 16/16 |

カテゴリ別 CER は synthetic の全 5 カテゴリで v0.2.9 と一致しました。

| カテゴリ（synthetic） | CER |
|---|---:|
| horizontal | 0.0000 |
| mixed | 0.0041 |
| vertical_ruby | 0.6757 |
| vertical_single | 0.0084 |
| vertical_two_col | 0.0034 |

全 4 データセット計 46/46 ページで、出力テキスト・行数・縦横別行数が一致しました。
検出器の全ロジットがビット一致することも `real_detector_tuning_keeps_logits_bit_identical`
で確認しています。

## 判定

- 検出器のグラフ融合により、全データセットで検出中央値が -13.2%〜-14.3% となり、
  ページ中央値は -6.1%〜-11.0%（drill 参考値 -7.1%）改善しました。
- 認識は synthetic -3.0%、32 行 -2.4%、127 行 -1.8%、drill -4.3% で退行はありません。
  CTC argmax の NEON 化と融合演算の効果を含みます。
- ピーク RSS は全データセットで -0.5%〜-3.5% と微減し、CER と全 46 ページの出力は不変です。
  ロード時間の +2.1%〜+3.5% は 3 モデルの読み込み・最適化の揺れの範囲で、
  ページ処理時間の短縮に比べて小さな差です。
- 公開 API の変更はありません。

## 生データと再現手順

生の A/B 結果はローカル `eval-local/release_v0.2.10/` に保存しました（git 管理外）。

```sh
cargo build --release --example eval_bench
cp "$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/examples/eval_bench" \
  eval-local/release_v0.2.10/bin/eval_bench_v0.2.10

python3 scripts/bench_ab.py \
  --base eval-local/release_v0.2.10/bin/eval_bench_v0.2.9 \
  --cand eval-local/release_v0.2.10/bin/eval_bench_v0.2.10 \
  --dataset-dir eval-local/synthetic \
  --models-dir orono-tiny-models \
  --rounds 3 --warmup 1 --runs 3 \
  --out-dir eval-local/release_v0.2.10/results/synthetic \
  --output-md eval-local/release_v0.2.10/results/synthetic/ab.md \
  --output-json eval-local/release_v0.2.10/results/synthetic/ab.json
```

`long_lines/set` は同じ条件（`--warmup 1 --runs 3`、出力先 `results/long_lines_set`）、
`long_lines/set127_10` は `--warmup 1 --runs 1`（出力先 `results/set127_10`）、
`drill/kokugo` は `--rounds 1 --warmup 0 --runs 1`（出力先 `results/drill_kokugo`）としました。
