# PBI-78: 認識器の exact frame width 評価（2026-12-15）

## 結論

`OronoConfig::exact_frame_width`（既定 `false`、setter は `with_exact_frame_width`）を任意設定として追加する。
既定の 8 フレームバケットは変えない。exact 幅は、信頼できる正解テキストを持つ 3 データセット（30 ページ）で
出力と CER が既定と一致した。一方、正解が仮の drill 16 ページでは 10 ページの出力が変わった。
実ページの確定した転記正解は用意できていないため、実ページでの精度は未検証と明記する。

## 実装

- `OronoConfig::exact_frame_width: bool`（既定 `false`）。`true` のとき認識器の入力を各行の本来の
  フレーム数（16 px 境界に丸めた値）にする。`Grouping::Exact` を本番経路で使う。
- `plan_cache_capacity` が `Some(n)`（`n > 0`）のとき `exact_frame_width = true` を
  `InvalidConfig` で拒否する。exact 幅は固定形状 plan のキー `(orientation, batch, frames)` を増やし、
  1 plan 約 20 MiB のメモリを圧迫するため。既定の容量 0（`None` / `Some(0)`）とは併用できる。
- `eval_bench` に `--exact-frame-width` を追加した。

## 評価条件

- 環境: Apple M1、`--release`、`tract` ランタイム、plan cache 容量 0。
- 計測日: 2026-12-15、base は `485a455`（PBI-90 まで適用済みの main）。
- モデル: ローカルの `orono-tiny-models`（リポジトリ外、git 管理外）。
- データセット:
  - `synthetic`: 10 ページ。テキストは生成スクリプトの描画内容で信頼できる。
  - `long_lines/set`: 10 ページ。生成スクリプトの描画内容で信頼できる。既定の CER は 0.0000。
  - `long_lines/set127_10`: 10 ページ。正解は信頼できるが、127 行ページのため既定 CER は 0.7489。
  - `drill/kokugo`: 16 ページ。正解 `.txt` は画像と無関係なダミーなので CER には使わない。

## CER と出力一致（`--runs 1 --include-text`）

| データセット | ページ数 | 既定 CER | exact CER | 出力一致（テキストと行数） |
|---|---:|---:|---:|---:|
| synthetic | 10 | 0.1383 | 0.1383 | 10/10 |
| long_lines/set | 10 | 0.0000 | 0.0000 | 10/10 |
| long_lines/set127_10 | 10 | 0.7489 | 0.7489 | 10/10 |
| drill/kokugo（診断のみ） | 16 | 5.2049 | 5.2031 | 6/16 |

- synthetic のカテゴリ別 CER は horizontal 0.0000、mixed 0.0041、vertical_ruby 0.6757、
  vertical_single 0.0084、vertical_two_col 0.0034 で、exact でも同じだった。
- drill で変わったページは `mixed/page_01` と `vertical_single/page_02`、`04`、`05`、`06`、`07`、
  `08`、`10`、`12`、`14` の 10 ページ。行数と縦横の行数は変わらない。
- 参考として実装前の一時スパイクで幅 4 と幅 2 も測った。`long_lines/set` の CER はどちらも
  0.0000 から 0.0045 に悪化し、10/10 ページで出力が変わった。幅 4 の drill 一致は 10/16、
  幅 2 は 5/16 だった。信頼できる正解で悪化しないのは exact（幅 1）だけだったため、公開 API は
  真偽値の `exact_frame_width` とし、幅 2 と 4 は選べないようにした。

## 速度とメモリ（`scripts/bench_ab.py`、interleaved 3 ラウンド）

synthetic は `--warmup 1 --runs 3`、long_lines/set127_10 は `--warmup 1 --runs 1`。
base と exact は同じバイナリにフラグだけを付けて切り替えた。

| 指標 | synthetic 既定 | synthetic exact | 差 | set127_10 既定 | set127_10 exact | 差 |
|---|---:|---:|---:|---:|---:|---:|
| ページ中央値 (ms) | 361.5 | 351.5 | -2.8% | 1193.1 | 811.7 | -32.0% |
| ページ p95 (ms) | 500.3 | 379.2 | -24.2% | 1622.2 | 848.4 | -47.7% |
| 認識 中央値 (ms) | 84.1 | 69.0 | -17.9% | 910.1 | 529.8 | -41.8% |
| ピーク RSS (MiB) | 343.2 | 331.7 | -3.4% | 500.5 | 363.4 | -27.4% |
| 出力一致 | - | - | 10/10 | - | - | 10/10 |

- 検出時間は synthetic で +2.2%、set127_10 で +0.9% で、ノイズ幅（±2%）程度だった。
- set127_10 ではページ中央値、p95、認識、ピーク RSS のすべてが改善した。

## 出力が変わる既知の挙動

exact 幅では短い行の末尾文字が変わり得る。既存の実測例では `(5)` が `(5` になる。
`docs/adr/0003-text-invariance-under-batching.md` と
`docs/eval/2026-12-15-perf-round2-spike.md` の H5 に記録がある。既定では 8 フレームバケットを使うため、
既定の出力は変わらない。速度・メモリを優先し、出力変化を受け入れられる場合だけ有効にする。

## 再現手順

```sh
cargo build --release --example eval_bench
eval_bench --dataset-dir eval-local/synthetic --models-dir orono-tiny-models \
  --warmup 0 --runs 1 --include-text \
  --output-json /tmp/pbi78-default.json
eval_bench --dataset-dir eval-local/synthetic --models-dir orono-tiny-models \
  --warmup 0 --runs 1 --include-text --exact-frame-width \
  --output-json /tmp/pbi78-exact.json
```
