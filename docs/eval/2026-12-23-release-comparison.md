# v0.2.7 リリース比較（2026-12-23）

## 対象

- **v0.2.7**: リリース準備コミットはドキュメント・バージョン表記・依存固定のみ。推論の挙動は比較時点の `main` と同じ
- **基準バージョン**: `v0.2.6`（`1d785dc`、直前のリリースタグ）

v0.2.6 タグ後に取り込まれた変更は PBI-110（任意のエンジン横断ページメモリ予算、既定 `None`）、
PBI-111（内部構造整理）、`AGENTS.md` の運用ルール、および tract-onnx 0.23.12 互換修正とその後の
0.23.11 固定です。公開 API の破壊的変更はなく、既定設定の出力・エラー順序は維持されています。

## 計測条件

- ホスト: Apple M1（macOS / Darwin arm64、8 コア、16 GiB）
- ビルド: `v0.2.6` タグと候補をそれぞれ worktree でチェックアウトし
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
- 時間差の表記: `v0.2.6 → v0.2.7` と、`v0.2.6` を基準にした変化率 `(v0.2.7 - v0.2.6) / v0.2.6 × 100`

## 結果

| データセット | Load (ms) | Page median (ms) | Page p95 (ms) | Detect median (ms) | Recognize median (ms) | Peak RSS (MiB) | Mean CER | 出力一致 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| synthetic | 324.3 → 303.9 (-6.3%) | 318.2 → 309.8 (-2.6%) | 340.6 → 332.9 (-2.3%) | 240.9 → 231.0 (-4.1%) | 76.4 → 77.6 (+1.5%) | 349.4 → 345.9 (-1.0%) | 0.1383 → 0.1383 | 10/10 |
| long_lines/set (32 行) | 346.2 → 331.7 (-4.2%) | 342.1 → 326.9 (-4.5%) | 345.4 → 333.3 (-3.5%) | 262.9 → 248.6 (-5.4%) | 78.7 → 78.5 (-0.2%) | 401.1 → 402.9 (+0.5%) | 0.0000 → 0.0000 | 10/10 |
| long_lines/set127_10 (127 行) | 310.7 → 314.9 (+1.4%) | 1098.4 → 1099.1 (+0.1%) | 1125.4 → 1119.2 (-0.6%) | 237.0 → 238.7 (+0.7%) | 860.0 → 859.5 (-0.1%) | 499.2 → 499.5 (+0.1%) | 0.7489 → 0.7489 | 10/10 |
| drill/kokugo（参考・1 ラウンド） | 300.2 → 324.9 (+8.2%) | 778.0 → 774.9 (-0.4%) | 1386.5 → 1379.8 (-0.5%) | 231.3 → 233.9 (+1.1%) | 546.4 → 544.2 (-0.4%) | 612.0 → 578.6 (-5.5%) | 5.2049 → 5.2049 | 16/16 |

カテゴリ別 CER（synthetic）は `v0.2.6` と `v0.2.7` で全カテゴリ一致した。

| カテゴリ | CER |
|---|---:|
| horizontal | 0.0000 |
| mixed | 0.0041 |
| vertical_ruby | 0.6757 |
| vertical_single | 0.0084 |
| vertical_two_col | 0.0034 |

`drill/kokugo` を含む全データセット計 46/46 ページで、出力テキスト・行数・縦横別行数が一致した。

## tract-onnx 0.23.12 の評価（0.23.11 固定の根拠）

リリース比較の途中で、依存を新規解決すると tract-onnx 0.23.12 が選ばれることに気づいた。
0.23.11 との同一データセット比較（interleaved A/B）は次のとおり。

| 対象 | Page median | Recognize median | 出力一致 |
|---|---:|---:|---:|
| set127_10（互換修正のみのビルド vs v0.2.6） | +15.5% | **+22.3%** | 10/10 |
| synthetic（リリース差分フル） | +5.9% | **+23.6%** | 10/10 |
| long_lines/set | -0.2% | **+20.5%** | 10/10 |
| set127_10 | +18.2% | **+23.1%** | 10/10 |
| drill/kokugo | +16.2% | **+26.1%** | 10/16（CER 5.2049 → 5.2060） |

- 互換修正だけを当てたビルド（`ee4572d`）でも set127_10 の認識 +22.3% が再現したため、
  原因は 0.2.7 のコード変更ではなく tract 0.23.12 側の挙動（BF16 経路・einsum 周辺の変更など）と判断した。
- 速度差が約 23% と大きく、drill では出力も変わったため、0.2.7 は `tract-onnx = "=0.23.11"` に固定する。
  固定解除は [PBI-112](../../pbi/2026-12-23-112-backlog-tract-upgrade-evaluation.md) で評価する。

## 判定

- 出力テキスト・行数・縦横別行数は全 46 ページで一致し、CER の変化はない。
- ページ中央値は -4.5%〜+0.1%、認識中央値は -0.4%〜+1.5%、ピーク RSS は -5.5%〜+0.5% で、
  固定した依存のもとでは実質同等（差はセッション間ノイズの範囲）。
- 公開 API は追加のみ（`OronoConfig::page_memory_budget_bytes` と `with_page_memory_budget_bytes`）。

## 生データと再現手順

生の A/B 結果はローカル `eval-local/release_v0.2.7/` に保存した（git 管理外）。
tract 0.23.12 で計測した分は `results-tract-0.23.12/` に分けて残している。

```sh
git worktree add --detach .worktrees/release-compare v0.2.6
(cd .worktrees/release-compare && RUSTC_WRAPPER= cargo build --release --example eval_bench)
cp "$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/examples/eval_bench" \
  eval-local/release_v0.2.7/bin/eval_bench_v0.2.6
RUSTC_WRAPPER= cargo build --release --example eval_bench
cp "$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/examples/eval_bench" \
  eval-local/release_v0.2.7/bin/eval_bench_v0.2.7

python3 scripts/bench_ab.py \
  --base eval-local/release_v0.2.7/bin/eval_bench_v0.2.6 \
  --cand eval-local/release_v0.2.7/bin/eval_bench_v0.2.7 \
  --dataset-dir eval-local/synthetic \
  --models-dir orono-tiny-models \
  --rounds 3 --warmup 1 --runs 3 \
  --out-dir eval-local/release_v0.2.7/results/synthetic \
  --output-md eval-local/release_v0.2.7/results/synthetic/ab.md \
  --output-json eval-local/release_v0.2.7/results/synthetic/ab.json
```

`long_lines/set` は同じ条件で `--runs 3`、`long_lines/set127_10` は `--runs 1`、
`drill/kokugo` は `--rounds 1 --warmup 0 --runs 1` とした。
