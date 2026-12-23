# v0.2.8 リリース比較（2026-12-23）

## 対象

- **v0.2.8**: リリース準備コミットはドキュメント・バージョン表記のみ。推論の挙動は比較時点の `main` と同じ
- **基準バージョン**: `v0.2.7` 相当（`8b88e43`、0.2.7 のリリース準備コミット。タグ `v0.2.7` は比較時点で未作成）

v0.2.7 後に取り込まれた変更は 2026-12-23 の大局的改善ラウンド（PBI-113〜130、PR #134）。
内部構造の整理・一時バッファの早期解放・モジュール分割で、公開 API・通常出力・エラー順序は変えない。

## 計測条件

- ホスト: Apple M1（macOS / Darwin arm64、8 コア、16 GiB）
- ビルド: 基準と候補をそれぞれ worktree でチェックアウトし
  `cargo build --release --example eval_bench`（既定 feature `tract`、既定 release profile、LTO なし）。
  両者とも tract-onnx 0.23.11 でビルド
- モデル: ローカルの `orono-tiny-models/`（公式 4 ファイル）
- データセット: `eval-local/` 配下（git 管理外）
  - `synthetic`: 5 カテゴリ × 2 ページ（10 ページ）。`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set`: 32 行 × 10 ページ。`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set127_10`: 127 行 × 10 ページ。`warmup 1 / runs 1 / 3 rounds`
  - `drill/kokugo`: 16 ページ。正解 `.txt` が画像と無関係なダミーのため CER には使わず、
    出力一致のみ確認（`warmup 0 / runs 1 / 1 round`）
- 計測方法: `scripts/bench_ab.py` による interleaved A/B。表の値は 3 ラウンドの中央値
  （drill は 1 ラウンド）。ピーク RSS は `/usr/bin/time -l` の maximum resident set size（プロセス全体）
- 時間差の表記: `v0.2.7 → v0.2.8` と、`v0.2.7` を基準にした変化率 `(v0.2.8 - v0.2.7) / v0.2.7 × 100`

## 結果

| データセット | Load (ms) | Page median (ms) | Page p95 (ms) | Detect median (ms) | Recognize median (ms) | Peak RSS (MiB) | Mean CER | 出力一致 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| synthetic | 303.3 → 309.6 (+2.1%) | 314.9 → 313.0 (-0.6%) | 340.0 → 336.3 (-1.1%) | 236.0 → 234.3 (-0.7%) | 78.3 → 78.5 (+0.3%) | 344.3 → 333.8 (-3.1%) | 0.1383 → 0.1383 | 10/10 |
| long_lines/set (32 行) | 341.5 → 331.6 (-2.9%) | 333.7 → 329.8 (-1.2%) | 339.6 → 332.1 (-2.2%) | 252.8 → 249.7 (-1.2%) | 80.7 → 79.9 (-1.0%) | 403.2 → 397.2 (-1.5%) | 0.0000 → 0.0000 | 10/10 |
| long_lines/set127_10 (127 行) | 308.6 → 320.2 (+3.8%) | 1112.1 → 1102.8 (-0.8%) | 1136.4 → 1131.6 (-0.4%) | 241.6 → 238.7 (-1.2%) | 870.6 → 865.4 (-0.6%) | 500.6 → 494.8 (-1.2%) | 0.7489 → 0.7489 | 10/10 |
| drill/kokugo（参考・1 ラウンド） | 303.0 → 322.9 (+6.6%) | 832.5 → 788.9 (-5.2%) | 1416.5 → 1397.7 (-1.3%) | 241.1 → 236.0 (-2.1%) | 563.3 → 555.8 (-1.3%) | 600.6 → 576.3 (-4.1%) | 5.2049 → 5.2049 | 16/16 |

カテゴリ別 CER は `v0.2.7` と `v0.2.8` で全カテゴリ一致した。

| カテゴリ（synthetic） | CER |
|---|---:|
| horizontal | 0.0000 |
| mixed | 0.0041 |
| vertical_ruby | 0.6757 |
| vertical_single | 0.0084 |
| vertical_two_col | 0.0034 |

`drill/kokugo` を含む全データセット計 46/46 ページで、出力テキスト・行数・縦横別行数が一致した。

## 判定

- 出力テキスト・行数・縦横別行数は全 46 ページで一致し、CER の変化はない。
- ページ中央値は -5.2%〜-0.6%、認識中央値は -1.3%〜+0.3%、ピーク RSS は -1.2%〜-4.1% で、
  退行はなく、メモリはわずかに改善している。ロード時間の ±7% はセッション間ノイズの範囲。
- 公開 API の変更はない。

## 生データと再現手順

生の A/B 結果はローカル `eval-local/release_v0.2.8/` に保存した（git 管理外）。

```sh
git worktree add --detach .worktrees/release-compare-028 8b88e43
(cd .worktrees/release-compare-028 && RUSTC_WRAPPER= cargo build --release --example eval_bench)
cp "$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/examples/eval_bench" \
  eval-local/release_v0.2.8/bin/eval_bench_v0.2.7
RUSTC_WRAPPER= cargo build --release --example eval_bench
cp "$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/examples/eval_bench" \
  eval-local/release_v0.2.8/bin/eval_bench_v0.2.8

python3 scripts/bench_ab.py \
  --base eval-local/release_v0.2.8/bin/eval_bench_v0.2.7 \
  --cand eval-local/release_v0.2.8/bin/eval_bench_v0.2.8 \
  --dataset-dir eval-local/synthetic \
  --models-dir orono-tiny-models \
  --rounds 3 --warmup 1 --runs 3 \
  --out-dir eval-local/release_v0.2.8/results/synthetic \
  --output-md eval-local/release_v0.2.8/results/synthetic/ab.md \
  --output-json eval-local/release_v0.2.8/results/synthetic/ab.json
```

`long_lines/set` は同じ条件で `--runs 3`、`long_lines/set127_10` は `--runs 1`、
`drill/kokugo` は `--rounds 1 --warmup 0 --runs 1` とした。
