# v0.2.4 tract vs ort 比較（2026-12-16）

v0.2.4（`main` / release 準備の版、推論コードは `08b2e4c` と同一）で、
既定の純 Rust `tract` と任意 feature の `ort`（ONNX Runtime 1.25.1、4 スレッド）を
同一環境・同一データ・`scripts/bench_ab.py` の interleaved A/B で比較した。

## 計測条件

- ホスト: macOS（Darwin arm64、Apple M1 8 コア）
- ビルド: `cargo build --release --example eval_bench`（tract）と
  `cargo build --release --features ort --example eval_bench`（ort）
- `ort` は `ORT_DYLIB_PATH` で Python パッケージ同梱の `libonnxruntime.1.25.1.dylib` を指定し、
  `--runtime ort --threads 4` で実行。`tract` は既定設定（引数なし）
- モデル: ローカルの `orono-tiny-models/`（公式 4 ファイル、SHA-256 検証済み）
- データセット: `eval-local/` 配下
  - `synthetic`: 10 ページ、`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set`: 32 行 × 10 ページ、`warmup 1 / runs 3 / 3 rounds`
  - `long_lines/set127_10`: 127 行 × 10 ページ、`warmup 1 / runs 1 / 3 rounds`
  - `drill/kokugo`: 16 ページ、出力一致のみ確認（`warmup 0 / runs 1 / 1 round`）
- 表記: `ort → tract` と、`ort` を基準にした `tract` の変化率 `(tract - ort) / ort × 100`

## 結果

### 1 頁中央値と出力一致

| データセット | ort 1 頁中央値 | tract 1 頁中央値 | tract の差 | p95 (ort → tract) | 平均 CER (ort → tract) | 出力一致 |
|---|---:|---:|---:|---:|---:|---:|
| synthetic | 346.6 ms | 336.4 ms | -2.9% | 402.2 → 363.8 ms | 0.1383 → 0.1383 | 10/10 |
| long_lines/set（32 行） | 371.9 ms | 329.7 ms | -11.3% | 389.6 → 341.9 ms | 0.0000 → 0.0000 | 10/10 |
| long_lines/set127_10（127 行） | 646.8 ms | 1139.6 ms | +76.2% | 713.9 → 1177.4 ms | 0.7489 → 0.7489 | 10/10 |

### 内訳（ort → tract）

| データセット | 検出中央値 | 認識中央値 | 初回ロード | ピーク RSS |
|---|---:|---:|---:|---:|
| synthetic | 293.8 → 251.7 ms (-14.3%) | 50.2 → 81.5 ms (+62.5%) | 155.2 → 343.4 ms (+121.3%) | 756.7 → 341.3 MiB (-54.9%) |
| long_lines/set（32 行） | 289.9 → 250.5 ms (-13.6%) | 82.3 → 79.0 ms (-4.0%) | 139.6 → 340.2 ms (+143.7%) | 824.7 → 407.6 MiB (-50.6%) |
| long_lines/set127_10（127 行） | 311.7 → 255.2 ms (-18.1%) | 329.4 → 885.2 ms (+168.8%) | 138.3 → 362.5 ms (+162.2%) | 843.2 → 500.3 MiB (-40.7%) |

### drill/kokugo の出力一致

- `drill/kokugo` 16 ページは正解 `.txt` が画像と無関係なダミーのため CER には使わない。
- 出力一致は **11/16 ページ**で、`vertical_single/page_02, 03, 08, 10, 14` の 5 ページでテキストが異なった
  （CER の差は小さく、全 16 ページで行数と縦横別行数は一致）。trusted な 3 データセット 30 ページでは一致するが、
  実ページ相当ではランタイム間の数値差により出力が完全一致しない場合がある。

## 所見

- **初版（2026-12-12）では ort が tract の約 3.49 倍速かった**（合成 10 頁で tract 2356.2 ms / ort 675.6 ms）。
  v0.2.4 では、同じ合成 10 頁で **tract 336.4 ms / ort 346.6 ms** となり、軽いページでは tract がわずかに上回る。
  tract は検出が速く（-14.3%）、ort は認識とロードが速い（認識 +62.5% は tract が遅い）。
- **32 行ページでも tract が上回る**（tract 329.7 ms / ort 371.9 ms、-11.3%）。
- **127 行ページでは ort が速い**（ort 646.8 ms / tract 1139.6 ms、tract は +76.2% 遅い）。
  認識が支配的になり、ort の認識 329.4 ms に対して tract は 885.2 ms（+168.8%）かかるため。
- **tract はピーク RSS が ort の約半分**（-40.7〜-54.9%）。**初回ロードは ort が速い**（約 138〜155 ms 対 343〜363 ms）。
- **CER は全データセットで一致**し、trusted な合成 10 頁・long_lines/set 10 頁・set127_10 10 頁で出力が一致した。
- 初版の ort 675.6 ms と現在の ort 346.6 ms は測定条件が一部異なるため参考値。v0.2.4 の tract と ort の
  比較は、同じバイナリ・同じ条件で交互に実行した今回の A/B を根拠とする。

## 生データ

ラウンドごとの生 JSON はローカル `eval-local/release_baseline/results/tract_vs_ort/` に保存した
（git 管理外）。再現コマンドは上の計測条件のとおり、tract/ort の実行ファイルを
`scripts/bench_ab.py --base <ort> --cand <tract>` に渡す。
