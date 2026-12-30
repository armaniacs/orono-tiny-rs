# v0.2.9 tract vs ort 比較（2026-12-30）

v0.2.9 で、既定の純 Rust `tract` と任意 feature の `ort`（ONNX Runtime 1.25.1、4 スレッド）を
同一環境・同一データ・`scripts/bench_ab.py` の interleaved A/B で比較した。
v0.2.4 時点では 127 行ページで `ort` が `tract` より 76.2% 速かったが、v0.2.9 の密ページ向けバッチ並列化により、
比較した 3 データセットすべてで `tract` が `ort` を上回った。

## 計測条件

- ホスト: macOS（Darwin arm64、Apple M1 8 コア）
- ビルド: `cargo build --release --example eval_bench`（`tract`）と
  `cargo build --release --features ort --example eval_bench`（`ort`、v0.2.9）
- `ort` は `ORT_DYLIB_PATH` で Python パッケージ同梱の `libonnxruntime.1.25.1.dylib` を指定し、
  `--runtime ort --threads 4` で実行。`tract` は既定設定（引数なし）
- モデル: ローカルの `orono-tiny-models/`（公式 4 ファイル、SHA-256 検証済み）
- データセット: `eval-local/` 配下
  - `synthetic`: 10 ページ、`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set`: 32 行 × 10 ページ、`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set127_10`: 127 行 × 10 ページ、`warmup 1 / runs 1 / 3 rounds`
  - `drill/kokugo`: 16 ページ、出力一致のみ確認（`warmup 0 / runs 1 / 1 round`、速度は参考値）
- 表記: `ort → tract` と、`ort` を基準にした `tract` の変化率 `(tract - ort) / ort × 100`

## 結果

### 1 頁中央値と出力一致

| データセット | ort 1 頁中央値 | tract 1 頁中央値 | tract の差 | p95 (ort → tract) | 平均 CER (ort → tract) | 出力一致 |
|---|---:|---:|---:|---:|---:|---:|
| synthetic | 338.5 ms | 318.5 ms | -5.9% | 356.6 → 347.6 ms | 0.1383 → 0.1383 | 10/10 |
| long_lines/set（32 行） | 369.1 ms | 328.0 ms | -11.1% | 379.1 → 335.8 ms | 0.0000 → 0.0000 | 10/10 |
| long_lines/set127_10（127 行） | 627.8 ms | 589.3 ms | -6.1% | 664.2 → 603.5 ms | 0.7489 → 0.7489 | 10/10 |

### 内訳（ort → tract）

| データセット | 検出中央値 | 認識中央値 | 初回ロード | ピーク RSS |
|---|---:|---:|---:|---:|
| synthetic | 279.6 → 238.6 ms (-14.7%) | 51.9 → 80.3 ms (+54.8%) | 129.6 → 326.9 ms (+152.3%) | 747.2 → 314.2 MiB (-57.9%) |
| long_lines/set（32 行） | 282.7 → 248.9 ms (-12.0%) | 86.1 → 78.7 ms (-8.6%) | 132.0 → 353.9 ms (+168.2%) | 811.5 → 388.7 MiB (-52.1%) |
| long_lines/set127_10（127 行） | 291.6 → 254.7 ms (-12.7%) | 335.1 → 335.9 ms (+0.2%) | 134.4 → 348.1 ms (+159.0%) | 827.5 → 403.0 MiB (-51.3%) |

### drill/kokugo（参考・出力一致のみ）

- `drill/kokugo` 16 ページは正解 `.txt` が画像と無関係なダミーのため CER には使わない。
- 出力一致は **11/16 ページ**で、`vertical_single/page_02, 03, 08, 10, 14` の 5 ページでテキストが異なった
  （CER の差は小さく、全 16 ページで行数と縦横別行数は一致）。v0.2.4 比較と同じ 5 ページである。
- 1 ラウンドの参考値では `ort` 530.9 ms / `tract` 813.6 ms で、縦書き単一列の重いページでは `ort` が速い
  （認識 229.3 ms 対 575.9 ms）。検出は `tract` が速く（-16.3%）、ピーク RSS は `tract` が小さい（-42.6%）。

## 所見

- **v0.2.9 の `tract` は、比較した標準 3 データセットすべてで `ort` より速い**。
  synthetic -5.9%、32 行ページ -11.1%、127 行ページ -6.1%。
- v0.2.4 では 127 行ページで `ort` 646.8 ms / `tract` 1139.6 ms（`tract` が +76.2% 遅い）だった。
  v0.2.9 のバッチ並列化で認識の差が縮み、127 行ページでも `tract` 589.3 ms / `ort` 627.8 ms と逆転した。
- 検出は `tract` が全データセットで 12.0〜14.7% 速い。ピーク RSS も `tract` が約半分（-51.3〜-57.9%）で、
  初回ロードは `ort` が 2.5〜2.7 倍速い。
- 認識は synthetic では `ort` が 54.8% 速いが、32 行ページでは `tract` が 8.6% 速く、
  127 行ページではほぼ同等（+0.2%）。縦書き単一列の重いページ（drill 参考値）では `ort` が速い。
- CER は全データセットで一致し、標準 3 データセット 30 ページで出力が一致した。

## 生データ

ラウンドごとの生 JSON はローカル `eval-local/release_v0.2.9/results/tract_vs_ort/` に保存した
（git 管理外）。再現は `eval_bench` を `--runtime ort --threads 4` で起動するラッパーと `tract` の
既定バイナリを `scripts/bench_ab.py --base <ort> --cand <tract>` に渡して行った。
