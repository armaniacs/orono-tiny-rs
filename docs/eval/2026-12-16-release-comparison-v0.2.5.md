# v0.2.5 リリース比較（2026-12-16）

## 対象

- **v0.2.5**: リリース準備コミットはドキュメント・バージョン表記のみ。推論コードは比較時点の `main`（`4b73c84`）と同一
- **基準バージョン**: `v0.2.4`（`a034882`、直前のリリースタグ）

v0.2.4 タグ後に取り込まれた変更は PBI-97〜99（Checking Team レビュー指摘の修正を含む）で、公開 API・出力・エラー順序は変更していない。

## 計測条件

- ホスト: Apple M1（macOS 27.2.1 / Darwin arm64、8 コア）
- ビルド: `v0.2.4` タグと `main` をそれぞれ worktree でチェックアウトし、`cargo build --release --example eval_bench`（既定 feature `tract`、既定 release profile）
- モデル: ローカルの `orono-tiny-models/`（公式 4 ファイル、SHA-256 検証済み）
- データセット: `eval-local/` 配下（git 管理外）
  - `synthetic`: 5 カテゴリ × 2 ページ（10 ページ）。`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set`: 32 行 × 10 ページ。`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set127_10`: 127 行 × 10 ページ。`warmup 1 / runs 1 / 3 rounds`
  - `drill/kokugo`: 16 ページ。正解 `.txt` が画像と無関係なダミーのため CER には使わず、出力一致のみ確認（`warmup 0 / runs 1 / 1 round`）
- 計測方法: `scripts/bench_ab.py` による interleaved A/B。表の値は 3 ラウンドの中央値（drill は 1 ラウンド）。ピーク RSS は `/usr/bin/time -l` の maximum resident set size（プロセス全体）
- 時間差の表記: `v0.2.4 → v0.2.5` と、`v0.2.4` を基準にした変化率 `(v0.2.5 - v0.2.4) / v0.2.4 × 100`

## 結果

| データセット | Load (ms) | Page median (ms) | Page p95 (ms) | Detect median (ms) | Recognize median (ms) | Peak RSS (MiB) | Mean CER | 出力一致 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| synthetic | 344.5 → 363.2 (+5.4%) | 356.0 → 354.5 (-0.4%) | 383.2 → 389.9 (+1.7%) | 266.5 → 271.6 (+1.9%) | 88.3 → 85.5 (-3.2%) | 339.9 → 344.4 (+1.3%) | 0.1383 → 0.1383 | 10/10 |
| long_lines/set (32 行) | 380.9 → 394.8 (+3.6%) | 396.9 → 389.3 (-1.9%) | 407.5 → 396.6 (-2.7%) | 306.0 → 294.9 (-3.6%) | 92.4 → 93.5 (+1.2%) | 411.5 → 399.8 (-2.8%) | 0.0000 → 0.0000 | 10/10 |
| long_lines/set127_10 (127 行) | 348.0 → 350.7 (+0.8%) | 1180.3 → 1182.0 (+0.1%) | 1234.3 → 1204.4 (-2.4%) | 274.7 → 278.7 (+1.5%) | 906.8 → 902.5 (-0.5%) | 499.1 → 499.6 (+0.1%) | 0.7489 → 0.7489 | 10/10 |

カテゴリ別 CER（synthetic）は `v0.2.4` と `v0.2.5` で全カテゴリ一致した。

| カテゴリ | CER |
|---|---:|
| horizontal | 0.0000 |
| mixed | 0.0041 |
| vertical_ruby | 0.6757 |
| vertical_single | 0.0084 |
| vertical_two_col | 0.0034 |

`drill/kokugo`（CER は正解がダミーのため対象外）は出力一致 `16/16` ページだった（全データセット計 46/46 ページ一致）。
参考値: Page median 833.0 → 805.1 ms（-3.4%）、Peak RSS 591.1 → 576.3 MiB（-2.5%）。

## 判定

- 出力テキスト・行数・縦横別行数は全 46 ページで一致し、CER の退行はない。
- ページ中央値は -1.9%〜+0.1%、検出中央値は -3.6%〜+1.9%、認識中央値は -3.2%〜+1.2%、ピーク RSS は -2.8%〜+1.3% で、今回の内部変更による有意な速度変化は見られない。
- Load は +0.8%〜+5.4% だった。ロードは単一セッション内の揺れが大きく、推論コードにロード経路の変更はないため、ノイズの範囲として扱う。
- 公開 API の破壊的変更はなく、既存利用者への挙動変更もない。

## 生データと再現手順

生の A/B 結果はローカル `eval-local/release_v0.2.5/` に保存した（git 管理外）。

```sh
git worktree add .worktrees/release-v0.2.4 v0.2.4
(cd .worktrees/release-v0.2.4 && cargo build --release --example eval_bench)
cp <target-dir>/release/examples/eval_bench eval-local/release_v0.2.5/bin/eval_bench_v0.2.4
cargo build --release --example eval_bench
cp <target-dir>/release/examples/eval_bench eval-local/release_v0.2.5/bin/eval_bench_v0.2.5

python3 scripts/bench_ab.py \
  --base eval-local/release_v0.2.5/bin/eval_bench_v0.2.4 \
  --cand eval-local/release_v0.2.5/bin/eval_bench_v0.2.5 \
  --dataset-dir eval-local/synthetic \
  --models-dir orono-tiny-models \
  --rounds 3 --warmup 1 --runs 3 \
  --out-dir eval-local/release_v0.2.5/results/synthetic \
  --output-md eval-local/release_v0.2.5/results/synthetic/ab.md \
  --output-json eval-local/release_v0.2.5/results/synthetic/ab.json
```

`long_lines/set` は同じ条件で `--runs 3`、`long_lines/set127_10` は `--runs 1`、`drill/kokugo` は
`--rounds 1 --warmup 0 --runs 1` とした。
