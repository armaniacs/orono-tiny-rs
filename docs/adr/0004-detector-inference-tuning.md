# ADR 0004: tract 検出器の推論高速化（専用スレッドプールと ReduceMax 書き換え）

## 状態

採用（PBI-64）

## 背景

既定ランタイム tract では、1 ページの処理時間の約 94% を検出器 Koume の推論が占めていた（`docs/eval/2026-12-15-tuning-round.md` §2）。
tract 0.23.11 の `SimpleState::run_plan_with_eval` で演算ごとの時間を集計したところ（1024×1024 入力、単一スレッド、リリースビルド）、内訳は次のとおりだった。

| 演算 | 時間 | ノード数 |
| --- | ---: | ---: |
| `Reduce<Max>`（長さ 2 の軸） | 約 610 ms | 6 |
| `OptMatMul` | 約 279 ms | 140 |
| `Mul` / `Add`（同じ活性化ブロック内） | 約 156 ms | 18 |
| その他 | 約 200 ms | |

`Reduce<Max>` は `1×65536×16×2` の最後の軸（長さ 2）に対する最大値で、ノード 1 つあたり約 100 ms かかっていた。
tract は出力 1 要素ごとにリダクションのカーネル呼び出しを行い、長さ 2 の軸ではその呼び出しのオーバーヘッドが支配的になる。
加えて、tract-linalg の `multithread-mm` feature が無効だったため、行列積は 1 コアで実行されていた。

## 決定

1. 検出器のグラフを型付け・declutter した後、optimize の前に書き換える。f32 の長さ 2 の軸に対する `Reduce<Max>` を、2 つの `Slice` と要素ごとの `Max` に置き換える（`rewrite_pairwise_max_reduces`）。どちらも 2 つの f32 から大きい方を選ぶ演算である。
2. `tract-linalg` の `multithread-mm` を有効にする（追加依存は純 Rust の rayon）。検出器 plan にだけ `RunOptions::executor` で専用の rayon プールを持たせる。スレッド数は `available_parallelism` を 1〜4 に収めた値で、1 ならプールを作らない。プール生成に失敗した場合も単一スレッドで続行する。
3. tract のグローバル既定 executor（`set_default_executor`）は変更しない。ライブラリ利用者が同じプロセスで tract を使っていても、その挙動には影響しない。

## 検証

- `real_detector_tuning_keeps_logits_bit_identical`（`#[ignore]`、実モデル）: 疑似乱数入力に対して、書き換え前の単一スレッド plan と、書き換え後の単一スレッド plan および 4 スレッド plan のロジット 2,097,152 値が、すべてビット単位で一致した。
- `pairwise_max_rewrite_matches_reduce_max`（CI で実行）: 負値、`f32::MAX` / `f32::MIN`、同値、±0、絶対値の極めて小さい値を含む入力で、書き換え前後の出力がビット単位で一致する。
- 既存の `real_models_match_onnxruntime_reference_outputs` も通る。
- A/B 計測の結果は `docs/eval/2026-12-15-tuning-round.md` §3 にある。

## 影響

- ピーク RSS が 5〜6% 増えた。4 スレッド化だけでは増えないため、書き換えで生じる `Slice` の中間テンソルによるものと推定している。数値は評価記録を参照。
- NaN を含む入力では、`Reduce<Max>`（`acc > v` による畳み込み）と要素ごとの `Max` で選ばれる値が異なる可能性がある。検出器の入力は letterbox で正規化した有限値で、上記の一致検証では出力が完全に一致しており、NaN による差は観測されていない（中間値の NaN の有無は直接検査していない）。
- `OronoOcr` のインスタンスごとに最大 4 スレッドのプールを持つ。多数のインスタンスを同時に動かす利用者では、スレッド数がその分増える。
- tract を更新するときは、`Reduce<Max>` の実装と `RunOptions::executor` の扱いを再確認する。
