# v0.2.6 リリース比較（2026-12-17）

## 対象

- **v0.2.6**: リリース準備コミットはドキュメント・バージョン表記のみ。推論コードは比較時点の `main`（`036c2b0`）と同一
- **基準バージョン**: `v0.2.5`（`d38c05c`、直前のリリースタグ）

v0.2.5 タグ後に取り込まれた変更は PBI-100〜109（および計測記録・PBI 台帳更新）。
公開 API の破壊的変更はなく、出力・エラー順序は維持されている。

## 計測条件

- ホスト: Apple M1（macOS / Darwin arm64、8 コア、16 GiB）
- ビルド: `v0.2.5` タグと候補 `main` をそれぞれ worktree でチェックアウトし
  `cargo build --release --example eval_bench`（既定 feature `tract`、既定 release profile、LTO なし）
- モデル: ローカルの `orono-tiny-models/`（公式 4 ファイル）
- データセット: `eval-local/` 配下（git 管理外）
  - `synthetic`: 5 カテゴリ × 2 ページ（10 ページ）。`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set`: 32 行 × 10 ページ。`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set127_10`: 127 行 × 10 ページ。`warmup 1 / runs 1 / 3 rounds`
  - `drill/kokugo`: 16 ページ。正解 `.txt` が画像と無関係なダミーのため CER には使わず、
    出力一致のみ確認（`warmup 0 / runs 1 / 1 round`）
- 計測方法: `scripts/bench_ab.py` による interleaved A/B。表の値は 3 ラウンドの中央値
  （drill は 1 ラウンド）。ピーク RSS は `/usr/bin/time -l` の maximum resident set size（プロセス全体）
- 時間差の表記: `v0.2.5 → v0.2.6` と、`v0.2.5` を基準にした変化率 `(v0.2.6 - v0.2.5) / v0.2.5 × 100`

## 結果

| データセット | Load (ms) | Page median (ms) | Page p95 (ms) | Detect median (ms) | Recognize median (ms) | Peak RSS (MiB) | Mean CER | 出力一致 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| synthetic | 317.7 → 318.8 (+0.4%) | 338.9 → 336.1 (-0.8%) | 399.7 → 450.9 (+12.8%) | 248.0 → 252.5 (+1.8%) | 80.8 → 85.9 (+6.3%) | 351.5 → 344.8 (-1.9%) | 0.1383 → 0.1383 | 10/10 |
| long_lines/set (32 行) | 320.3 → 331.9 (+3.6%) | 338.1 → 330.0 (-2.4%) | 375.3 → 347.0 (-7.5%) | 252.1 → 251.6 (-0.2%) | 83.4 → 78.2 (-6.2%) | 411.6 → 405.4 (-1.5%) | 0.0000 → 0.0000 | 10/10 |
| long_lines/set127_10 (127 行) | 323.5 → 305.6 (-5.5%) | 1113.8 → 1127.0 (+1.2%) | 1139.4 → 1145.9 (+0.6%) | 244.5 → 262.0 (+7.2%) | 865.9 → 865.1 (-0.1%) | 499.3 → 500.7 (+0.3%) | 0.7489 → 0.7489 | 10/10 |
| drill/kokugo（参考・1 ラウンド） | 304.2 → 328.1 (+7.8%) | 889.4 → 789.9 (-11.2%) | 1503.1 → 1424.3 (-5.2%) | 269.0 → 240.4 (-10.6%) | 605.5 → 552.2 (-8.8%) | 575.8 → 578.2 (+0.4%) | 5.2049 → 5.2049 | 16/16 |

カテゴリ別 CER（synthetic）は `v0.2.5` と `v0.2.6` で全カテゴリ一致した。

| カテゴリ | CER |
|---|---:|
| horizontal | 0.0000 |
| mixed | 0.0041 |
| vertical_ruby | 0.6757 |
| vertical_single | 0.0084 |
| vertical_two_col | 0.0034 |

`drill/kokugo` を含む全データセット計 46/46 ページで、出力テキスト・行数・縦横別行数が一致した。

## 判定

- 出力テキスト・行数・縦横別行数は全 46 ページで一致し、CER の退行はない。
- 標準 3 データセットのページ中央値は synthetic -0.8%、long_lines/set -2.4%、
  set127_10 +1.2%、ピーク RSS は -1.9%〜+0.3% で、大きな退行は見られない。
- 今回のセッションでは synthetic の認識中央値 +6.3%・p95 +12.8%、set127_10 の検出中央値 +7.2% を
  観測した。一方で、同一変更を分離した計測（[PBI-100/103/105 計測記録](2026-12-17-pbi100-103-105-measurements.md)）では
  synthetic のページ中央値 -5.4%（PBI-100）、認識中央値 -2.2%（PBI-103）、
  3600×4800 の大画像で検出 -6.2%・ピーク RSS -9.4%（PBI-105）と改善しており、
  単一ラウンドの drill はページ中央値 -11.2% だった。ロード値も ±5.5% 変動しており、
  ホスト負荷・熱状態によるセッション間ノイズが大きい。出力・CER の一致を優先して判定し、
  特定ページの p95 外れ値は退行とは断定しない。
- 公開 API の破壊的変更はなく、既存利用者への挙動変更もない。
  （`from_bytes` のサイズ上限と download のキャッシュ先エラーは新たな入力検証境界として CHANGELOG に記載）

## 生データと再現手順

生の A/B 結果はローカル `eval-local/release_v0.2.6/` に保存した（git 管理外）。

```sh
git worktree add --detach .worktrees/release-compare v0.2.5
(cd .worktrees/release-compare && \
  CARGO_TARGET_DIR="$PWD/../../target" cargo build --release --example eval_bench)
cp target/release/examples/eval_bench eval-local/release_v0.2.6/bin/eval_bench_v0.2.5
(cd .worktrees/release-compare && git checkout --detach 036c2b0 && \
  CARGO_TARGET_DIR="$PWD/../../target" cargo build --release --example eval_bench)
cp target/release/examples/eval_bench eval-local/release_v0.2.6/bin/eval_bench_v0.2.6

python3 scripts/bench_ab.py \
  --base eval-local/release_v0.2.6/bin/eval_bench_v0.2.5 \
  --cand eval-local/release_v0.2.6/bin/eval_bench_v0.2.6 \
  --dataset-dir eval-local/synthetic \
  --models-dir orono-tiny-models \
  --rounds 3 --warmup 1 --runs 3 \
  --out-dir eval-local/release_v0.2.6/results/synthetic \
  --output-md eval-local/release_v0.2.6/results/synthetic/ab.md \
  --output-json eval-local/release_v0.2.6/results/synthetic/ab.json
```

`long_lines/set` は同じ条件で `--runs 3`、`long_lines/set127_10` は `--runs 1`、
`drill/kokugo` は `--rounds 1 --warmup 0 --runs 1` とした。
