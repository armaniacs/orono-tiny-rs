# v0.2.9 リリース比較（2026-12-30）

## 対象

- **v0.2.9**: 2026-12-30 の高速化・堅牢化ラウンドを適用したビルド
- **基準バージョン**: v0.2.8（`eval-local/release_v0.2.8/bin/eval_bench_v0.2.8`）

v0.2.9 の主な変更は、密なページで inflight 予算により直列化される認識バッチを、並列度ぶんのリクエストが予算に収まるよう分割する点です。あわせて CTC デコードの softmax 省略、RGB 双一次サンプリングの内部画素高速経路、行ジオメトリ計算の共有、PSE の `seeded` 配列廃止、入力境界の堅牢化を含みます。公開 API は変更していません。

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
- 時間差の表記: `v0.2.8 → v0.2.9` と、`v0.2.8` を基準にした変化率 `(v0.2.9 - v0.2.8) / v0.2.8 × 100`
- 実行時のホストは他プロセスの影響を受ける負荷があり、合成・短行データセットの小さい差はノイズを含みます。set127_10 は 3 ラウンドとも同方向の大きな差でした。

## 結果

| データセット | Load (ms) | Page median (ms) | Page p95 (ms) | Detect median (ms) | Recognize median (ms) | Peak RSS (MiB) | Mean CER | 出力一致 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| synthetic | 332.9 → 328.0 (-1.5%) | 334.5 → 332.8 (-0.5%) | 354.6 → 358.3 (+1.0%) | 249.4 → 248.8 (-0.2%) | 82.6 → 83.3 (+0.8%) | 332.0 → 311.5 (-6.2%) | 0.1383 → 0.1383 | 10/10 |
| long_lines/set (32 行) | 355.9 → 344.8 (-3.1%) | 349.9 → 344.3 (-1.6%) | 354.0 → 346.2 (-2.2%) | 266.2 → 262.2 (-1.5%) | 83.1 → 81.7 (-1.7%) | 399.3 → 393.0 (-1.6%) | 0.0000 → 0.0000 | 10/10 |
| long_lines/set127_10 (127 行) | 317.5 → 313.4 (-1.3%) | 1102.8 → 565.7 (-48.7%) | 1126.4 → 592.9 (-47.4%) | 237.4 → 238.9 (+0.6%) | 865.1 → 328.0 (-62.1%) | 495.2 → 405.5 (-18.1%) | 0.7489 → 0.7489 | 10/10 |
| drill/kokugo（参考・1 ラウンド） | 310.7 → 330.0 (+6.2%) | 809.0 → 805.8 (-0.4%) | 1429.4 → 1427.0 (-0.2%) | 246.1 → 247.1 (+0.4%) | 565.0 → 565.9 (+0.2%) | 590.8 → 554.4 (-6.2%) | 5.2049 → 5.2049 | 16/16 |

カテゴリ別 CER は synthetic の全 5 カテゴリで v0.2.8 と一致しました。

| カテゴリ（synthetic） | CER |
|---|---:|
| horizontal | 0.0000 |
| mixed | 0.0041 |
| vertical_ruby | 0.6757 |
| vertical_single | 0.0084 |
| vertical_two_col | 0.0034 |

全 4 データセット計 46/46 ページで、出力テキスト・行数・縦横別行数が一致しました。

## 判定

- 127 行の長行ページでは、バッチ分割により認識が並列実行され、ページ中央値 -48.7%、認識中央値 -62.1%、ピーク RSS -18.1% となりました。検出時間と CER はほぼ不変で、出力は 10/10 ページ一致です。
- synthetic と long_lines/set はページ中央値 -0.5%〜-1.6%、認識中央値もほぼ横ばいで、退行は確認されていません（ホスト負荷の揺れを含む）。ピーク RSS は全データセットで -1.6%〜-18.1% 改善しました。
- 公開 API の変更はありません。

## 生データと再現手順

生の A/B 結果はローカル `eval-local/release_v0.2.9/` に保存しました（git 管理外）。

```sh
cargo build --release --example eval_bench
cp "$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/examples/eval_bench" \
  eval-local/release_v0.2.9/bin/eval_bench_v0.2.9

python3 scripts/bench_ab.py \
  --base eval-local/release_v0.2.9/bin/eval_bench_v0.2.8 \
  --cand eval-local/release_v0.2.9/bin/eval_bench_v0.2.9 \
  --dataset-dir eval-local/synthetic \
  --models-dir orono-tiny-models \
  --rounds 3 --warmup 1 --runs 3 \
  --out-dir eval-local/release_v0.2.9/results/synthetic_rc \
  --output-md eval-local/release_v0.2.9/results/synthetic_rc/ab.md \
  --output-json eval-local/release_v0.2.9/results/synthetic_rc/ab.json
```

`long_lines/set` は同じ条件（`--runs 3`、出力先 `results/long_lines_set`）、
`long_lines/set127_10` は `--runs 1`（出力先 `results/set127_10`）、
`drill/kokugo` は `--rounds 1 --warmup 0 --runs 1`（出力先 `results/drill_kokugo`）としました。
