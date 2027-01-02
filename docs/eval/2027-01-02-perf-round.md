# 検出器・CTC デコード高速化ラウンド（2027-01-02）

## 対象と不変条件

- **対象**: 既定の純 Rust `tract` バックエンド（v0.2.9 作業ツリー）
- **不変条件**
  - 公開 API は変更しない。
  - 既定 feature の純 Rust ビルドを維持する（新しい外部クレートは不使用）。
  - 検出器のグラフ書き換えは全ロジットをビット一致させる。実モデルの
    `real_detector_tuning_keeps_logits_bit_identical` で検証する。
  - 評価 4 データセット 46 ページ（の出力テキスト・行数・縦横別行数・CER）が
    変更前後で一致することを確認する。
  - 不採用案と実測値をこの文書に残す。

## 計測環境

- ホスト: Apple M1（8 コア、macOS / Darwin arm64、16 GiB）
- ツールチェイン: rustc 1.101.0 / cargo 1.101.0
- ビルド: `cargo build --release --example eval_bench`（既定 release profile、LTO なし）
- モデル: ローカルの `orono-tiny-models/`（公式 4 ファイル）
- データセット: `eval-local/` 配下（git 管理外）
  - `synthetic`: 5 カテゴリ × 2 ページ（10 ページ）
  - `long_lines/set127_10`: 127 行 × 10 ページ
  - ほか出力一致確認用に `long_lines/set`（32 行 × 10 ページ）、`drill/kokugo`（16 ページ）
- 計測中のホストは他プロセス（Spotlight / エディタなど）の影響で load average が
  5〜12 前後と高く、絶対値は無負荷時（v0.2.9 のリリース比較記録）より大きく出ている。
  前後比較は `scripts/bench_ab.py` の interleaved A/B（3 ラウンド中央値）の比率で読む。
  下記の最終結果は最終ビルドを 3 ラウンド交互に実行した中央値。

## 実装した高速化

### 1. 検出器 expand 活性化の融合（`TransposeBiasRelu`）

`/blocks.{0,1,2}/expand/expand.2/Relu.low` は `MoveAxis(3 -> 1)`、バイアス加算、
`Max(_, +0.0)` の 3 ノードに分解されていた。開始時点の検出器プロファイルでは
`MoveAxis` 6 ノードで 16.2 ms、`OptBinChain(Add+Max)` 3 ノードで 14.7 ms
（expand の 3 ブロック分が約 9.8 ms/ブロック）だった。

`fuse_expand_transpose_bias_relu` がこの形だけを厳密に照合し、1 パスで
`out[n, c, y, x] = max(x[n, y, x, c] + bias[c], 0.0)` を計算する
`TransposeBiasRelu` に置き換える。出力の値は元の f32 演算順序と同じで、
ビット一致する。3 ノードが置き換わり、検出器プロファイルの同区間は
約 5.6〜6.4 ms になった（3 ノード合計、4 スレッド時）。

- 出力チャネル面は 256x256x4 B = 256 KiB 間隔で、全チャネルが同じ L1 セットに
  マップされる。最初の単純な全チャネル一括実装は 59.9 ms（3 ノード合計）に
  悪化したため不採用にした（後述）。
- 16 チャネル（元配列の 1 キャッシュライン）単位のタスクに分け、各タスク内で
  8 行ブロックと 16 画素タイルを回し、検出器の既存 executor プールで並列化する。
  これで書き込みの L1 セット競合を避けている。

### 2. 検出器 LayerNorm affine の融合（`LastAxisAffine`）

local-FFN の LayerNorm 後に残っていた `Add(Mul(x, scale), bias)` の 3 ペアは
`Mul` 3 ノード 5.8 ms と `Add` 3 ノード 5.6 ms（合計約 11.4 ms）を消費していた。
`fuse_last_axis_affine` が、最終軸長に一致するブロードキャスト定数 `scale` /
`bias` を持つ `Add(Mul(x, scale), bias)` を `LastAxisAffine` に置き換える。
乗算と加算は別々の f32 演算のまま（FMA にはしない）なのでビット一致する。
最終軸方向を NEON で処理し、10.8 ms 前後の 2 パスがプロファイル上位から消えた。

### 3. 検出器のマスク選択融合（`WhereScalar`）

`/blocks.{0,1,2}/Where*` の `Iff(mask, x, 0.0)` が 9 ノードで 7.3 ms を消費していた。
`mask` が `x` の末尾軸に対するブロードキャスト（例: `[1,1,H,W]` を
`[1,C,H,W]` に適用）で、fallback が f32 スカラー定数のときだけ
`WhereScalar` に置き換える。マスクを 1 回だけ読み、出力の連続領域を
executor プールで分割して処理する。プロファイルでは 9 ノード合計 3.0〜3.5 ms に
なった。

### 4. CTC argmax の NEON 化

`greedy_decode` の行ごとの argmax 走査は要素ごとに `is_finite` を判定しており、
1.7 M 要素の合成テストで 5.61 ms/decode かかっていた。

NEON 版 `argmax_finite_row_neon` は 4 要素単位で
- 厳密な「最初の最大値」を保つため `vcgtq_f32` + `vbslq_f32` の strict 比較で更新し、
  レーン統合時も同値なら添字の小さい方を採用する。
- 有限性は `(bits & 0x7fffffff) >= 0x7f80_0000` の整数比較でホットループ中は
  分岐せずに蓄積し、非有限が見つかったときだけ先頭列を探して同じエラーを返す。

により、スカラ実装と同じ添字・同じエラー列・同じ `f32` 値を返す。
`recognize::ctc::tests::bench_decode`（200 steps x 8708 vocab、release）の
`optimized` は変更前 5.61 ms/decode、変更後 3.82〜4.25 ms/decode だった
（同テスト内の旧参照実装比で 1.84x）。

## 不採用・却下案の記録

| # | 案 | 実測結果 | 不採用理由 |
|---|---|---|---|
| 1 | `TransposeBiasRelu` を全 64 チャネル一括・タイルなしで実装 | 3 ノード合計 59.9 ms（元の `MoveAxis`+`OptBinChain` 約 30 ms より悪化） | 256 KiB 間隔の全チャネル書き込みが L1 セット競合を起こす。8 行ブロック + 16 画素タイルに変更し、並列化後の 5.6〜6.4 ms を採用 |
| 2 | `TransposeBiasRelu` を 8 チャネルブロックでシリアル実行 | 3 ノード合計 13.2 ms（4 チャネルブロックで 12.1 ms） | 改善するが並列化余地が大きいため、16 チャネルタスク + executor 並列を採用 |
| 3 | `TRACT_LAZY_PACK_MIN_BYTES` を scoped knob で 64 KiB に固定 | 検出器プロファイルで `OptMatMulPack` 13.6 / 11.0 ms → 5.2 ms、wall 223.7 / 202.8 / 203.6 ms → 197.9 / 199.1 / 200.1 ms。一方、実ページ A/B（synthetic）は detect 中央値 212.9 → 215.3 ms（+1.1%）で差が確認できず | 実ページでは明確な改善にならず、固定しきい値の他 CPU への影響も未検証のため見送り |
| 4 | `TRACT_CPU_ISA=-apple-amx` で AMX を無効化 | 縦 4x40 の認識プロファイルでシンボリック 35.8 → 38.7 ms、固定形状 29.1 → 37.0 ms | AMX 無効化は逆効果 |

## 結果（interleaved A/B）

`base` は変更前作業ツリーの `eval_bench`、`cand` は今回の変更を適用した
`eval_bench`。ホスト負荷が高いため各ラウンドの生値は
`eval-local/perf_round_20270102/` に保存した。

### synthetic（10 ページ、warmup 1 / runs 2 / 3 ラウンド）

| 指標 | Base | Candidate | 差 |
|---|---:|---:|---:|
| Load (ms) | 335.8 | 322.8 | -3.9% |
| Page median (ms) | 325.6 | 296.7 | -8.9% |
| Page p95 (ms) | 349.0 | 314.1 | -10.0% |
| Detect median (ms) | 244.0 | 211.7 | -13.2% |
| Recognize median (ms) | 81.6 | 82.7 | +1.3% |
| Peak RSS (MiB) | 308.3 | 303.4 | -1.6% |
| Mean CER | 0.1383 | 0.1383 | 0.0000 |
| 出力一致 | - | - | 10/10 |

synthetic は行数が少なく認識時間の割合が小さいため、認識の差（+1.3%）はノイズ範囲。

### long_lines/set127_10（127 行 × 10 ページ、warmup 1 / runs 1 / 3 ラウンド）

| 指標 | Base | Candidate | 差 |
|---|---:|---:|---:|
| Load (ms) | 344.1 | 341.1 | -0.9% |
| Page median (ms) | 608.7 | 560.3 | -8.0% |
| Page p95 (ms) | 669.1 | 570.5 | -14.7% |
| Detect median (ms) | 261.5 | 224.7 | -14.1% |
| Recognize median (ms) | 346.4 | 335.9 | -3.0% |
| Peak RSS (MiB) | 405.9 | 403.5 | -0.6% |
| Mean CER | 0.7489 | 0.7489 | 0.0000 |
| 出力一致 | - | - | 10/10 |

### 出力一致（全 46 ページ）

`eval_bench --warmup 0 --runs 1 --include-text` を変更前後で実行し、
`predicted_text`・`line_count`・`vertical_lines`・`horizontal_lines`・CER を比較。

| データセット | 一致 |
|---|---:|
| synthetic | 10/10 |
| long_lines/set（32 行） | 10/10 |
| long_lines/set127_10 | 10/10 |
| drill/kokugo | 16/16 |

## 不採用・ガードの証明

- **ビット一致ガードの負の証明**: `TransposeBiasRelu` の ReLU 境界を一時的に
  `max(1.0)` に変えると `real_detector_tuning_keeps_logits_bit_identical` が
  0/2,097,152 一致（max |diff| = 11.76）で失敗することを確認し、元に戻した。
- **書き換え数のガードの負の証明**: `fuse_where_scalar` の呼び出しを一時的に
  外すと `real_detector_speed_rewrites_match_shipped_graph` が
  `WhereScalar: left 0, right 9` で失敗することを確認し、元に戻した。

## 再現手順

```sh
cargo build --release --example eval_bench
cp "$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/examples/eval_bench" \
  eval-local/perf_round_20270102/bin/eval_bench_final

python3 scripts/bench_ab.py \
  --base eval-local/perf_round_20270102/bin/eval_bench_base \
  --cand eval-local/perf_round_20270102/bin/eval_bench_final \
  --dataset-dir eval-local/synthetic --models-dir orono-tiny-models \
  --rounds 3 --warmup 1 --runs 2 \
  --out-dir eval-local/perf_round_20270102/ab_final_synthetic \
  --output-md eval-local/perf_round_20270102/ab_final_synthetic.md \
  --output-json eval-local/perf_round_20270102/ab_final_synthetic.json

ORONO_MODELS_DIR=./orono-tiny-models cargo test --release --lib \
  real_detector_tuning_keeps_logits_bit_identical -- --ignored --nocapture
ORONO_MODELS_DIR=./orono-tiny-models cargo test --release --lib \
  real_detector_speed_rewrites_match_shipped_graph -- --ignored --nocapture
ORONO_MODELS_DIR=./orono-tiny-models cargo test --release --lib \
  recognize::ctc::tests::bench_decode -- --ignored --nocapture
```
