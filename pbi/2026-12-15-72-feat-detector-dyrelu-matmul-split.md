# PBI: 検出器の DyReLU 型活性化で行列積を出力列ごとに分け、stride 4 の Slice をなくす

## ユーザーストーリー
ライブラリ利用者として、既定の純 Rust ランタイムで 1 ページをさらに速く処理したい。いまは検出器の時間の約 29% が、活性化ブロックで生じる stride 4 の `Slice`（1M 要素の切り出し 24 回）に使われているからだ。

## ビジネス価値
- 試作では、検出が 26.7%、ページが 20.4% 短くなった（synthetic）。出力はビット単位で変わらない。
- 公開 API、既定 feature、純 Rust のビルドは変わらない。

## BDD受け入れシナリオ

```gherkin
Scenario: 検出が速くなり、出力は変わらない
  Given 既定設定の OronoOcr
  When synthetic、long_lines/set、long_lines/set127_10、drill/kokugo の全ページを recognize する
  Then 検出の中央値が base よりノイズ幅（±2%）を超えて短くなる
  And 認識テキストと縦横別の行数が base と全ページ一致する

Scenario: ロジットがビット単位で一致する
  Given 書き換えない検出器 plan と、書き換えた検出器 plan（1 スレッドと 4 スレッド）
  When 同じ疑似乱数入力で推論する
  Then text_logits の全要素がビット単位で一致する

Scenario: 形の違うグラフは書き換えない
  Given 活性化ブロックと同じ形をしていない ReduceMax を含むモデル
  When 書き換えを適用する
  Then そのノードは書き換えられず、出力も変わらない
```

## 受け入れ基準
- [x] declutter の後、`rewrite_pairwise_max_reduces` の前に、次の形をグラフの構造で照合して書き換える（ノード名には頼らない）
  - `EinSum`（`[1,N,8] × [1,8,64]`）→ `Reshape(.., [64] → [16,4])` → 最後の軸の `Slice` 0..2 と 2..4 → 要素ごとの `Add` / `Mul` → 最後の軸（長さ 2）の `Reduce<Max>`
- [x] 書き換え後は、重みを出力列 k（0〜3）ごとに `[1,8,16]` に分けた行列積 4 本と、元と同じ順序の要素ごとの演算（加算、乗算、加算、最大値）にする
- [x] 公式の検出器で 6 ブロックが書き換えられたことを、テストで確認する（書き換え数を返す）
- [x] 実モデルで、書き換え前後と 1 スレッド / 4 スレッドの間でロジットがビット一致する
- [x] 4 データセットの interleaved A/B（synthetic は 5 ラウンド、他は 3 ラウンド）で、速度、ロード、RSS、出力一致を記録する
- [x] ADR 0004 に追記する（または ADR 0006 を作る）

## テスト戦略（t_wadaスタイル）

### 実モデル（ignored）
- `real_detector_dyrelu_split_keeps_logits_bit_identical`: 疑似乱数 3 種で、書き換え前の plan と書き換え後の 1 / 4 スレッド plan を比べる。

### 単体（CI）
- 同じ形の小さな TypedModel（N を小さくしたもの）を組み立て、書き換え前後の出力がビット一致し、`Slice` がなくなること。
- 照合条件を満たさないグラフ（Slice の範囲が違う、定数でない、軸の長さが 4 でない）は書き換えないこと。

## 実装アプローチ
- **Red**: 小さなモデルの一致テストと、照合しないケースのテスト。
- **Green**: 試作 `rewrite_dyrelu`（`eval-local/perf2/spike.patch`）を基に、照合を厳密にして移す。試作は書き換えの後に declutter を全体にかけ直して不要なノードを消していたが、パッチの範囲で片付ける方法を先に検討する（ロード時間への影響を見る）。
- **Refactor**: `rewrite_pairwise_max_reduces` と照合の補助関数を共有する。

## 見積もり
3 ストーリーポイント

## 技術的考慮事項
- 依存関係: 71（内訳の確認に使う。必須ではない）
- 定数 `a_k`（`[1,0]`）と `0.5` はモデルから読み取り、値を決め打ちしない。
- 書き換えで、要素ごとの演算の順序（`(y_k + a_k) * t + y_{k+2} * s`、その後 max）を変えない。融合乗算加算（FMA）に置き換えると丸めが変わる。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "fn load_detector_with\|fn rewrite_pairwise_max_reduces" src/backend/tract.rs
```

確認済み（2026-12-15）: 活性化ブロックの declutter 後の形は `docs/eval/2026-12-15-perf-round2-spike.md` の H1a にある。tract は optimize のときに、`Slice` をさらに長さ 1 ずつの切り出しに分ける。

### 落とし穴
- 試作では書き換え後に `into_decluttered()` を全体にかけ直していた。ロードが約 10 ms（+2.2%）増えたのはこのためと見ている。
- `t`（ゲート側の入力）は `MoveAxis` の出力で、`Mul` の入力のどちらに来るかは固定ではない。両方の並びを照合する。

## 実測結果（2026-12-15）
`docs/eval/2026-12-15-perf-round2-spike.md` の H1a: synthetic でページ中央値 454.3 → 361.4 ms（-20.4%）、検出中央値 354.7 → 259.8 ms（-26.7%）、出力一致 10/10。組み合わせ（H1a + H3 + H6）では 4 データセット全 46 ページが一致した。

## Definition of Done
- [ ] A/B 結果を `docs/eval/` に記録し、CHANGELOG を更新する
- [ ] CI が通り main にマージされる
