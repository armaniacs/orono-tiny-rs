# リリース基準比較（2026-12-16）: v0.2.0 / v0.2.1 / v0.2.3 → main

## 目的

今後のリリースプロセスで速度・精度の退行や変化を確認するための基準データとして、
過去のリリースタグ `v0.2.0` / `v0.2.1` / `v0.2.3` と比較時点の `main` を同じ環境・同じデータ・
同じ手順で比較した。更新後のリリースでも、直前のリリースタグ（またはこの基準）に対して同じ手順で
比較し、結果を `docs/eval/` に残す。

## 比較対象

| バージョン | コミット | 備考 |
|---|---|---|
| `v0.2.0` | `35e1697` | リリースタグ |
| `v0.2.1` | `6299c1a` | リリースタグ |
| `v0.2.3` | `d283d65` | リリースタグ（この比較時点の直前リリース） |
| `main` | `08b2e4c` | v0.2.3 以降の変更（NEON ReduceMax 最適化、PBI-91〜96 の配送分）を含む |

## 計測条件

- ホスト: macOS（Darwin arm64、Apple M1 8 コア）
- ビルド: 各タグと `main` をそれぞれ worktree でチェックアウトし、`cargo build --release --example eval_bench`
  （既定 feature `tract`、既定の release profile）。生成したバイナリを `eval-local/release_baseline/bin/` に保存して計測した
- モデル: ローカルの `orono-tiny-models/`（公式 4 ファイル、SHA-256 検証済み）
- データセット: `eval-local/` 配下（リポジトリ外・git 管理外）
  - `synthetic`: 5 カテゴリ × 2 ページ（10 ページ）。`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set`: 32 行 × 10 ページ。`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set127_10`: 127 行 × 10 ページ。`warmup 1 / runs 1 / 3 rounds`
  - `drill/kokugo`: 16 ページ。正解 `.txt` が画像と無関係なダミーのため CER には使わず、出力一致のみ確認（`warmup 0 / runs 1 / 1 round`）
- 計測方法: `scripts/bench_ab.py` で基準タグと `main` を交互に実行（ラウンドごとに順序を入れ替える interleaved A/B）。
  表の値は 3 ラウンドの中央値。ピーク RSS は `/usr/bin/time -l` の maximum resident set size（プロセス全体）
- 出力一致: 全ページの認識テキスト、行数、縦横別行数が一致するかを確認
- 時間差の表記: `old → main` と、`main` を基準にした変化率 `(main - old) / old × 100`

## 結果

### synthetic

| 指標 | v0.2.0 → main | 差 | v0.2.1 → main | 差 | v0.2.3 → main | 差 |
|---|---:|---:|---:|---:|---:|---:|
| Load (ms) | 758.5 → 327.0 | -56.9% | 462.7 → 328.0 | -29.1% | 362.9 → 352.4 | -2.9% |
| Page median (ms) | 1418.5 → 339.7 | -76.1% | 468.9 → 332.1 | -29.2% | 344.6 → 336.9 | -2.2% |
| Page p95 (ms) | 1641.1 → 373.1 | -77.3% | 503.2 → 353.7 | -29.7% | 369.7 → 358.9 | -2.9% |
| Detect median (ms) | 1334.9 → 250.1 | -81.3% | 365.1 → 252.6 | -30.8% | 262.5 → 254.8 | -2.9% |
| Recognize median (ms) | 78.4 → 77.2 | -1.6% | 103.8 → 81.1 | -21.9% | 82.7 → 82.9 | +0.3% |
| Peak RSS (MiB) | 701.3 → 337.5 | -51.9% | 293.4 → 339.9 | +15.9% | 330.3 → 332.4 | +0.6% |
| Mean CER | 0.1383 → 0.1383 | 変化なし | 0.1383 → 0.1383 | 変化なし | 0.1383 → 0.1383 | 変化なし |

カテゴリ別 CER（すべての比較で `old → main` が一致）:

| カテゴリ | CER |
|---|---:|
| horizontal | 0.0000 |
| mixed | 0.0041 |
| vertical_ruby | 0.6757 |
| vertical_single | 0.0084 |
| vertical_two_col | 0.0034 |

出力一致（テキスト・行数・縦横行数）: v0.2.0 `10/10` / v0.2.1 `10/10` / v0.2.3 `10/10`

### long_lines/set（32 行 × 10 ページ）

| 指標 | v0.2.0 → main | 差 | v0.2.1 → main | 差 | v0.2.3 → main | 差 |
|---|---:|---:|---:|---:|---:|---:|
| Load (ms) | 746.4 → 318.7 | -57.3% | 496.8 → 344.0 | -30.8% | 376.1 → 356.2 | -5.3% |
| Page median (ms) | 1346.3 → 317.3 | -76.4% | 473.6 → 332.7 | -29.7% | 356.5 → 352.7 | -1.1% |
| Page p95 (ms) | 1367.8 → 327.3 | -76.1% | 479.2 → 340.2 | -29.0% | 362.6 → 358.2 | -1.2% |
| Detect median (ms) | 1277.5 → 240.2 | -81.2% | 371.1 → 252.9 | -31.9% | 275.0 → 269.8 | -1.9% |
| Recognize median (ms) | 69.0 → 77.5 | +12.3% | 102.3 → 79.7 | -22.1% | 81.9 → 83.2 | +1.6% |
| Peak RSS (MiB) | 425.9 → 401.5 | -5.7% | 384.0 → 401.8 | +4.6% | 411.2 → 406.5 | -1.1% |
| Mean CER | 0.0000 → 0.0000 | 変化なし | 0.0000 → 0.0000 | 変化なし | 0.0000 → 0.0000 | 変化なし |

出力一致（テキスト・行数・縦横行数）: v0.2.0 `10/10` / v0.2.1 `10/10` / v0.2.3 `10/10`

### long_lines/set127_10（127 行 × 10 ページ）

| 指標 | v0.2.0 → main | 差 | v0.2.1 → main | 差 | v0.2.3 → main | 差 |
|---|---:|---:|---:|---:|---:|---:|
| Load (ms) | 745.7 → 327.0 | -56.1% | 480.0 → 319.5 | -33.4% | 349.4 → 322.5 | -7.7% |
| Page median (ms) | 2072.6 → 1108.4 | -46.5% | 1529.2 → 1123.4 | -26.5% | 1139.1 → 1139.8 | +0.1% |
| Page p95 (ms) | 2233.9 → 1127.6 | -49.5% | 1568.7 → 1210.7 | -22.8% | 1208.1 → 1244.0 | +3.0% |
| Detect median (ms) | 1293.4 → 243.7 | -81.2% | 360.6 → 250.0 | -30.7% | 259.7 → 252.1 | -2.9% |
| Recognize median (ms) | 777.6 → 864.2 | +11.1% | 1166.5 → 873.5 | -25.1% | 876.9 → 880.1 | +0.4% |
| Peak RSS (MiB) | 581.0 → 502.7 | -13.5% | 461.6 → 499.5 | +8.2% | 500.6 → 500.3 | -0.1% |
| Mean CER | 0.7489 → 0.7489 | 変化なし | 0.7489 → 0.7489 | 変化なし | 0.7489 → 0.7489 | 変化なし |

出力一致（テキスト・行数・縦横行数）: v0.2.0 `10/10` / v0.2.1 `10/10` / v0.2.3 `10/10`

### drill/kokugo（出力一致のみ・CER は正解がダミーのため対象外）

- v0.2.0 → main: `16/16` ページ一致
- v0.2.1 → main: `16/16` ページ一致
- v0.2.3 → main: `16/16` ページ一致

以上より、各比較で信頼できる正解を持つ 3 データセット 30 ページと drill 16 ページの計 46 ページで
出力テキスト・行数・縦横別行数が一致した。CER も synthetic（0.1383）、long_lines/set（0.0000）、
set127_10（0.7489）ですべて一致した。

## 所見

- **v0.2.3 → main**: synthetic ページ中央値 -2.2%、long_lines/set -1.1%、set127_10 +0.1%。
  検出中央値は -1.9〜-2.9%。v0.2.3 タグ後に追加された NEON ReduceMax 最適化（PR #97）による変化で、
  出力・CER・ピーク RSS は変わっていない。直前に配送した PBI-91/92/93/94/96 は通常の `tract` 単一ページ
  経路の速度・出力を変えていない。
- **v0.2.1 → main**: ページ中央値 -26.5〜-29.7%、ロード -29.1〜-33.4%、検出 -30.7〜-31.9%、
  認識 -21.9〜-25.1%。出力は全ページ一致。ピーク RSS は +4.6〜+15.9%（並列ロード PBI-74 などの
  既存の計測記録と整合する）。
- **v0.2.0 → main**: 検出が約 81% 短縮され、ページ中央値 -46.5〜-76.4%、ロード -56.1〜-57.3%。
  出力・CER は一致。認識中央値の差（-1.6〜+12.3%）は既定の plan cache 方針変更（PBI-70、容量 0）で
  説明される既知の変化。ピーク RSS は -5.7〜-51.9%。
- 速度の絶対値はホストの負荷や熱状態で揺れるため、リリース判断ではこの基準レポートの値と直接比較するより、
  同じ手順で取得した新旧バイナリの interleaved A/B の差分と出力一致を重視する。

## 再現手順

```sh
# 比較したいタグを worktree でチェックアウトし、それぞれ release の eval_bench をビルド
git worktree add .worktrees/release-v0.2.3 v0.2.3
(cd .worktrees/release-v0.2.3 && cargo build --release --example eval_bench)
cargo build --release --example eval_bench

mkdir -p eval-local/release_baseline/bin eval-local/release_baseline/results
cp /path/to/old/target/release/examples/eval_bench eval-local/release_baseline/bin/eval_bench_v0.2.3
cp target/release/examples/eval_bench eval-local/release_baseline/bin/eval_bench_main

# 例: synthetic を 3 ラウンド interleaved で比較
python3 scripts/bench_ab.py \
  --base eval-local/release_baseline/bin/eval_bench_v0.2.3 \
  --cand eval-local/release_baseline/bin/eval_bench_main \
  --dataset-dir eval-local/synthetic \
  --models-dir orono-tiny-models \
  --rounds 3 --warmup 1 --runs 3 \
  --out-dir eval-local/release_baseline/results/synthetic/v0.2.3 \
  --output-md eval-local/release_baseline/results/synthetic/v0.2.3/ab.md \
  --output-json eval-local/release_baseline/results/synthetic/v0.2.3/ab.json
```

`long_lines/set` は同じ条件で `--runs 3`、`long_lines/set127_10` は `--runs 1`、`drill/kokugo` は
出力一致のみ確認する目的で `--rounds 1 --warmup 0 --runs 1` とした。

## 生データと限界

- ラウンドごとの生 JSON はローカル `eval-local/release_baseline/results/` に保存した（git 管理外）。
  本文書には集計値と出力一致件数を記録する。
- `drill/kokugo` の CER は正解 `.txt` が画像と無関係なダミーなので、数値を精度指標として扱わない。
- 実スキャン画像の確定正解は用意していないため、実ページでの精度変化はこの比較の対象外。
- `--release` は既定 profile（LTO なし）。利用側が LTO を有効にした場合の数値は異なり得る。
