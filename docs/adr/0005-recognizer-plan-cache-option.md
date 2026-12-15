# ADR 0005: 認識器 plan cache の容量を選べるようにし、既定はメモリ優先にする

## 状態

採用（PBI-66、PBI-70）。既定（`plan_cache_capacity: None`）は容量 0 で、固定形状 plan を作らず形状汎用（シンボリック）plan だけを使う。`OronoConfig::plan_cache_capacity` で上書きでき、`Some(32)` で 0.2.0 までと同じ固定形状 plan のキャッシュになる。

## 背景

チューニングラウンドでピーク RSS の内訳を調べたところ、支配的なのはページのバッファではなく、認識器の固定形状 plan だった。

- `real_pages_plan_key_distribution_is_recorded`（ignored、release）を synthetic 10 ページで実行した。plan cache は 31 エントリまで増え、プロセスの RSS は 122 MiB から 675 MiB に増えた（1 plan あたり約 18 MiB）。
- 固定形状 plan 8 個（縦、batch 4、frames 16〜72）を構築した直後の RSS 増加は 1 個あたり約 10.5 MiB だった。各 plan を 1 回実行すると、さらに合計約 75 MiB 増えた。一方、シンボリック plan の構築による増加は約 0.4 MiB だった。
- 同じ入力で 1 回の推論時間を比べると、シンボリック plan は固定形状 plan より 25〜45% 遅かった（batch 4、frames 16〜72）。

ページのバッファのコピー削減（RGB8 入力の借用、Luma8 入力のグレースケール直接利用）も試した。しかし synthetic の A/B では、ピーク RSS は -0.3%、ページ中央値は +1.2% で、どちらもノイズ幅（±2%）に収まった。そのため採用しなかった。

## 計測（シンボリック plan のみ vs 固定形状 plan、interleaved A/B）

| 条件 | ページ中央値 | 認識中央値 | ピーク RSS | 出力一致 |
| --- | --- | --- | --- | --- |
| synthetic、warm（`--warmup 1 --runs 3`） | 421.9 → 447.6 ms（+6.1%） | 71.0 → 98.7 ms（+38.9%） | 711.8 → 299.6 MiB（-57.9%） | 10/10 |
| synthetic、cold（`--warmup 0 --runs 1`） | 477.6 → 446.6 ms（-6.5%） | 125.9 → 98.1 ms（-22.1%） | 679.1 → 294.1 MiB（-56.7%） | 10/10 |
| 127 行 × 10 ページ、cold | 1094.1 → 1574.7 ms（+43.9%） | 730.9 → 1201.5 ms（+64.4%） | 516.0 → 459.3 MiB（-11.0%） | 10/10 |

いずれも CER は変わらなかった。

- cold で速くなるのは、初めて現れる形状ごとに固定形状 plan を構築する費用がなくなるためである。
- 127 行ページは、大きなバッチを同じ形状で何度も推論する。そのため 1 回あたりの速度差がそのまま効き、plan の個数も少ないのでメモリの差も小さい。

## 出力の差

- 乱数入力で、固定形状 plan とシンボリック plan のロジットを比べた（縦横 × batch 1/3/4/8 × frames 8〜136 の 40 形状）。縦はすべてビット単位で一致した。横は batch が 2 以上のとき、最大で約 1.4 の差があった。
- 同じ入力を onnxruntime 1.25.1 でも推論した（batch 3、frames 16）。tract の固定形状 plan、シンボリック plan、1 行ずつ batch 1 で推論した結果は、いずれも onnxruntime と同程度（テンソル全体の最大差は横 1.55、縦 1.33）離れており、どれか 1 つの経路だけが外れているわけではなかった。
- argmax（CTC で文字を決める値）は、比べたすべての形状で一致した（`symbolic_and_concretized_plans_agree_on_argmax`、ignored）。

## 決定

1. 既定値はメモリ優先（容量 0）にする。速度とメモリのどちらが有利かはワークロードで決まるが、メンテナがメモリを優先すると判断した。密なページでは遅くなる（127 行ページでページ中央値 +44%）ので、その影響と戻し方（`Some(32)`）を CHANGELOG と `OronoConfig` の doc に明記する。
2. `OronoConfig::plan_cache_capacity: Option<usize>` と `with_plan_cache_capacity` を追加する。`None` は組み込みの既定（容量 0）、`Some(n)` は LRU 容量 `n`、`Some(0)` は固定形状 plan を作らない。`OronoConfig` は `#[non_exhaustive]` なので、フィールドの追加は非破壊である。
3. ort ランタイムと `Some(_)` の組み合わせは `InvalidConfig` にする。黙って無視される設定を拒否する、`intra_threads` と同じ方針である。
4. キャッシュにある形状だけ固定形状 plan を使うハイブリッド方式は採らない。横書きでロジットが一致しないため、同じ入力でも処理の履歴で結果が変わり得るからだ。

## 影響

- 既定設定のピーク RSS は軽いページで約 6 割下がる。ページを 1 回ずつ処理する用途では速くもなる。同じ形状が繰り返し現れる用途や密なページでは遅くなる。
- 速度を優先する利用者は `with_plan_cache_capacity(Some(32))` で 0.2.0 までの挙動に戻せる。
- 横書きで 2 行以上をまとめて推論するとロジットが変わり得るため、既定設定の出力が 0.2.0 と一致することは保証しない。評価したページでは認識テキストはすべて一致した。
- ADR 0002 の容量 32 は、固定形状 plan を使う場合の目安として有効である。

## 追補: シンボリック plan の Relu の単項演算化（PBI-73）

既定のシンボリック plan が固定形状 plan より遅い原因の大部分は、Relu（`Max(x, 0)`）17 ノードだった（縦 batch 4 × frames 40 で 9.5 ms 対 0.6 ms）。tract 0.23.11 の `find_most_efficient_config`（`ops/binary.rs`）は、要素数が 32 を超えると証明できるときだけ by-scalar の専用カーネル（`OptMaxByScalar`）を選ぶ。`batch` と `length` がシンボルのままだと証明できず、汎用の `Max` が残る。シンボルスコープへの下限の assertion（`batch>=1`、`length>=16`）では解消しなかった。

`rewrite::relu_to_unary`（`src/backend/tract/rewrite.rs`）は、`load_recognizer` の declutter の後で、f32 の `Max(x, +0.0)`（第 2 引数がビット表現 0 のスカラー定数）を要素ごとの単項演算 `x.max(0.0)` に置き換える。ほかの定数、`Max(0, x)`、定数でない `Max` は書き換えない。tract は単項演算を前後の Q/DQ と量子化領域の `LookupTable` へ融合する。

- 書き換えは固定形状 plan の元になる base モデルにも入る。`real_recognizer_relu_rewrite_keeps_logits_bit_identical` が、縦横 × 5 形状で、シンボリック plan と固定形状 plan のどちらもロジットがビット一致することを確認する（公式モデルで各 15 ノード）。
- `x.max(0.0)` は tract の `Max` と同じ `f32::max` で、符号つきゼロと非正規化数を含む入力でビット一致する（単体テスト）。NaN は検証していない。上流で非有限値を拒否している（PBI-31、37）。
- 固定形状 plan との差は残る（縦 batch 4 × frames 40 の行列積で 15.2 ms 対 9.8 ms）。PBI-79 で扱う。
- tract を更新するときは、`find_most_efficient_config` の判定と `element_wise!` マクロの扱いを再確認する。

計測は `docs/eval/2026-12-15-perf-round2-results.md` §PBI-73 にある。
