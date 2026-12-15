# PBI: 認識器の Relu を単項演算に置き換え、シンボリック plan を速くする

## ユーザーストーリー
ライブラリ利用者として、既定（メモリ優先、plan cache 容量 0）の設定のまま認識を速くしたい。いまのシンボリック plan は固定形状 plan より 25〜45% 遅く、その差の半分以上は Relu（`Max(x, 0)`）が汎用の二項演算のまま実行されていることから来ているからだ。

## ビジネス価値
- 試作では、既定設定の認識が 21% 短くなった。出力は既定経路とビット単位で変わらない。
- 0.2.1 で既定をメモリ優先にしたことによる認識の遅れ（ADR 0005）の大半を取り戻せる。

## BDD受け入れシナリオ

```gherkin
Scenario: 既定設定で認識が速くなり、出力は変わらない
  Given 既定設定（plan_cache_capacity: None）の OronoOcr
  When 4 データセットの全ページを recognize する
  Then 認識の中央値が base よりノイズ幅を超えて短くなる
  And 認識テキストと縦横別の行数が base と全ページ一致する

Scenario: シンボリック plan のロジットがビット単位で一致する
  Given 書き換えないシンボリック plan と、書き換えたシンボリック plan
  When 縦横、batch 1〜8、frames 1〜72 の疑似乱数入力で推論する
  Then ロジットの全要素がビット単位で一致する

Scenario: 0 以外の定数との Max は書き換えない
  Given Max(x, 0.5) や Max(0, x) を含むモデル
  When 書き換えを適用する
  Then それらのノードは変わらない
```

## 受け入れ基準
- [x] f32 の `Max(x, c)` で、`c` がスカラー定数の +0.0（ビット表現 0）であり、`x` が第 1 引数のノードだけを、`x.max(0.0)` の要素ごとの単項演算に置き換える
- [x] 単項演算は tract の `element_wise!` マクロ（`ElementWiseMiniOp`）で定義する。純 Rust で、追加依存はない
- [x] 公式の縦横モデルで、それぞれ 15 ノードが書き換えられることをテストで確認する
- [x] 固定形状 plan（`plan_cache_capacity: Some(n)`）の経路にも同じ書き換えをかけるかを決める。かける場合は固定形状 plan どうしのビット一致も確認する（決定: 元になる base に入るので両方にかかる。両方ビット一致を確認した）
- [x] 書き換えによるロード時間の増加をノイズ幅以内に抑える（試作では declutter のかけ直しで +4.7%）
- [x] 4 データセットの interleaved A/B を記録する。ADR 0005 に追記する

## テスト戦略（t_wadaスタイル）

### 実モデル（ignored）
- `real_relu_rewrite_keeps_symbolic_logits_bit_identical`: 縦横 × 7 形状でビット一致を確認する。

### 単体（CI）
- `Max(x, +0.0)` だけを含む小さなモデルで、書き換え前後の出力が、負値、+0.0、-0.0、非正規化数、無限大、NaN を含む入力でビット一致すること。
- `Max(x, 0.5)`、`Max(0, x)`、`Max(x, y)`（定数でない）は書き換えないこと。

## 実装アプローチ
- **Red**: 小さなモデルの一致テストと、書き換え対象外のテスト。
- **Green**: 試作 `rewrite_relu`（`eval-local/perf2/spike.patch`）を移す。`load_recognizer` の declutter の後で適用する。
- **Refactor**: declutter のかけ直しをやめ、書き換えを declutter の前に入れられないか、または declutter を 1 回で済ませられないかを確かめる。

## 見積もり
3 ストーリーポイント

## 技術的考慮事項
- 依存関係: 71（内訳の確認に使う。必須ではない）
- 原因: tract 0.23.11 の `find_most_efficient_config`（`ops/binary.rs`）は `gt_tdim(要素数, 32)` で専用カーネルを選ぶが、要素数がシンボルを含むと false になる。シンボルスコープの assertion（`batch>=1`、`length>=16`）では解決しなかった。
- 置き換えた単項演算は、tract の optimize で前後の Q/DQ と一緒に量子化領域の `LookupTable` へ融合される（`QuantizeLinearI8` は 68 → 53 ノード）。この融合後もビット一致することを実モデルで確認済み。
- tract を更新するときは、この判定が変わっていないかと、`element_wise!` マクロの扱いを確認する。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "fn load_recognizer\|fn fallback_plan\|fn concretize" src/backend/tract.rs
```

確認済み（2026-12-15）: 固定形状 plan では、Relu は `OptMaxByScalar`（17 ノード、計 0.6 ms）になる。シンボリック plan では汎用の `Max`（計 9.5 ms）のまま残る。

### 落とし穴
- tract の `Max` は f32 で `a.max(b)` を使う。単項演算も `x.max(0.0)` にし、引数の順序を変えない。
- 書き換え後も、シンボリック plan と固定形状 plan の行列積の差（15.2 ms 対 9.8 ms）は残る。本 PBI では扱わない（PBI-79）。

## 実測結果（2026-12-15）
`docs/eval/2026-12-15-perf-round2-spike.md` の H3: synthetic で認識中央値 100.5 → 79.4 ms（-21.0%）、ページ中央値 -5.2%、出力一致 10/10。演算単体では縦横とも 24〜28% 短くなり、14 形状でビット一致した。

## Definition of Done
- [x] A/B 結果を `docs/eval/` に記録し、CHANGELOG を更新する
- [ ] CI が通り main にマージされる
