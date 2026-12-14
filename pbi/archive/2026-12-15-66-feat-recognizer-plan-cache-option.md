# PBI: ピークメモリの主因を特定し、メモリ優先の選択肢を用意する

## ユーザーストーリー
ライブラリ利用者として、メモリの限られた環境でも動かしたい。いまは 10 ページ程度の処理でプロセスのピーク RSS が約 700 MiB に達する。

## ビジネス価値
- ピーク RSS の主因を実測で特定する。
- 既定の挙動を変えずに、メモリを優先したい利用者が選べる設定を用意する。

## 当初案と変更点

当初は、ページ単位の大きなバッファのコピー削減（RGB 変換の借用化、テンソル入出力・logits のコピー削減）を予定していた。調査の結果は次のとおりで、方針を変えた。

- tract 0.23.11 は、`Tensor` を作るとき（`from_datum`）も ndarray に戻すとき（`into_plain_array`）も、自前の整列バッファへ必ずコピーする。そのため安全なコードのままでは、テンソル入出力のコピーを消せない。
- RGB8 入力の借用と Luma8 入力のグレースケール直接利用は実装して A/B を取ったが、ピーク RSS -0.3%、ページ中央値 +1.2% でノイズ幅（±2%）に収まった。計測プロトコルに従い不採用とした（コードは入れていない）。
- 代わりに RSS の内訳を調べた。synthetic 10 ページで認識器の固定形状 plan が 31 個キャッシュされ、RSS は 122 MiB から 675 MiB に増えていた。ピーク RSS の主因は plan cache だった。

## BDD受け入れシナリオ

```gherkin
Scenario: 既定の挙動は変わらない
  Given OronoConfig::default()
  Then plan_cache_capacity は None で、固定形状 plan を 32 個までキャッシュする

Scenario: メモリ優先の設定ではピーク RSS が下がる
  Given OronoConfig::default().with_plan_cache_capacity(Some(0))
  When synthetic の 10 ページを処理する
  Then 固定形状 plan は 1 つも作られない
  And ピーク RSS が既定より大きく下がり、認識テキストは全ページ一致する

Scenario: ort ランタイムでは拒否する
  Given RuntimeKind::Ort と plan_cache_capacity = Some(0)
  When validate する
  Then OronoError::InvalidConfig になる
```

## 受け入れ基準
- [x] ピーク RSS の主因を実測で特定し、記録する
- [x] `OronoConfig::plan_cache_capacity: Option<usize>` と `with_plan_cache_capacity` を追加する（非破壊。既定 `None` で従来どおり）
- [x] `Some(0)` では固定形状 plan を作らず、シンボリック plan だけで推論する
- [x] ort ランタイムと `Some(_)` の組み合わせを `InvalidConfig` にする
- [x] 固定形状 plan とシンボリック plan の出力差を、乱数入力と onnxruntime で調べて記録する
- [x] warm・cold・密なページの 3 条件で A/B を記録する
- [x] eval_bench に `--plan-cache-capacity` を追加する

## テスト戦略（t_wadaスタイル）

### 単体（CI）
- `plan_cache_capacity_defaults_to_the_built_in_capacity`、`ort_runtime_rejects_plan_cache_capacity`（config）
- `bdd_plan_cache_capacity_override_is_a_valid_tract_config`、`bdd_ort_runtime_rejects_plan_cache_capacity`（公開 API）

### 実モデル（ignored）
- `zero_plan_cache_capacity_runs_everything_on_symbolic_plans`: 62 行の混在ページで、plan cache のヒット・ミスが 0 件、エントリ数が 0 で、シンボリック plan が縦横とも構築される。
- `symbolic_and_concretized_plans_agree_on_argmax`: 縦横 × batch 1/3/8 × frames 8/40/136 で argmax が一致する。

## 見積もり
5 ストーリーポイント

## 技術的考慮事項
- 依存関係: 63, 65
- 判断の詳細と計測値は `docs/adr/0005-recognizer-plan-cache-option.md` にある。
- 既定値を「シンボリック plan のみ」に変えると、軽いページのメモリは約 6 割減る。ただし 127 行ページでは +44% 遅くなるので、既定値は変えなかった。

## 実測結果（2026-12-15）

`docs/eval/2026-12-15-tuning-round.md` §5 を参照。

## Definition of Done
- [x] 計測結果を評価記録・ADR・CHANGELOG に反映し、CI が通り main にマージされる
