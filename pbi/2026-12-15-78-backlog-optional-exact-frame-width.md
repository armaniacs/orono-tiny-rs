# PBI: 認識器のパディング幅を任意で狭くする設定（既定は変えない）

## ユーザーストーリー
速度とメモリを優先するライブラリ利用者として、認識器の入力を行の長さぴったりで推論させたい。8 フレーム単位のバケット（`FRAME_BUCKET_SIZE`）は固定形状 plan を使い回すためのもので、既定のシンボリック plan だけを使うときは、パディング分の計算とメモリが余分にかかっているからだ。

## ビジネス価値
- 試作では、バケットなしで認識が 8.5〜49.8% 短くなり、ピーク RSS も最大 28.7% 下がった。
- ただし drill では認識テキストが 16 ページ中 10 ページで変わった。精度が上がるか下がるかは分からないので、既定にはできない。

## 優先度
- 順位: 2 / 6
- RICEスコア: 0.67（Reach=2 / Impact=2 / Confidence=50% / Effort=3 SP）
- 根拠: 速度・メモリへの効果は大きいが、drill で出力テキストが変わるため正解付き実ページでの精度評価が必須で、再開条件を満たしていない。条件が満たされた場合の価値は高いので 2 位に置く。

## BDD受け入れシナリオ

```gherkin
Scenario: 既定の挙動は変わらない
  Given OronoConfig::default()
  When recognize する
  Then 8 フレーム単位のバケットで推論され、出力は現行と一致する

Scenario: 任意の設定で狭い幅を使う
  Given 狭い幅を選ぶ設定
  When 127 行のページを recognize する
  Then 認識時間とピーク RSS が既定より小さい

Scenario: 精度を評価してから提供する
  Given 正解テキスト付きの実ページ
  When 既定と狭い幅で CER を比べる
  Then 差を記録し、悪化する場合は設定を追加しない
```

## 受け入れ基準
- [x] 着手の条件を満たしたことを確認する（下記の再開条件）
- [x] 正解付きの実ページで、既定とバケットなし（必要なら幅 2、4）の CER を比べて記録する
  - 確定した実ページ正解は用意できなかったため、利用者の速度・メモリ優先の要望を再開条件として着手した。信頼できる正解のある synthetic / long_lines 3 データセットと、診断用の drill で比較し、実ページ精度は未検証と明記した
- [x] 悪化しない場合に限り、`OronoConfig` に任意の設定を追加する（名前と型は設計で決める）。既定値は現行の 8 フレームのまま
- [x] doc に、出力が既定と変わり得ることを明記する

## テスト戦略（t_wadaスタイル）

### 単体（CI）
- 設定値ごとのバケット計算（`frame_bucket`）の表駆動テスト。
- 既定設定でバケット幅が 8 のままであること。

### 実モデル（ignored）
- 既存の `real_model_text_is_recorded_over_workers_and_max_batch_size` を、設定値ごとに記録する。

## 実装アプローチ
- **Red**: 設定とバケット計算のテスト。
- **Green**: `Grouping` の選択を設定から決める。
- **Refactor**: テスト専用だった `Grouping::Exact` の扱いを整理する。

## 見積もり
3 ストーリーポイント（精度評価を含む）

## 技術的考慮事項
- 依存関係: なし
- `src/recognize/mod.rs` のコメントに、短い行を自分の幅だけで推論すると末尾の文字が落ちる（`(5` と `(5)`）という実測が書かれている。drill の変化はこれと合っている。
- 固定形状 plan（`plan_cache_capacity: Some(n)`）と組み合わせると、形状の種類が増えて plan cache が効きにくくなる。容量 0 のときだけ有効にするかを決める。

### 再開条件
- 正解テキストが確定した実ページ（drill の正解は仮のもの）が評価用に用意できたとき。
- または、利用者から速度・メモリ優先の設定の要望があったとき。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "FRAME_BUCKET_SIZE\|enum Grouping\|Grouping::Exact" src/recognize/mod.rs
```

確認済み（2026-12-15）: `Grouping::Exact` はテスト専用で、本番は常に `Grouping::Bucket`。

## 実測結果（2026-12-15）
`docs/eval/2026-12-15-perf-round2-spike.md` の H5。バケットなしの出力一致は synthetic 10/10、long_lines/set 10/10、long_lines/set127_10 10/10、drill/kokugo 6/16。幅 4 は drill で 10/16、幅 2 は 5/16。

### 実装後の評価

詳細は `docs/eval/2026-12-15-pbi78-exact-frame-width.md`。

- 公開設定は `OronoConfig::exact_frame_width: bool`（既定 `false`）と `with_exact_frame_width`。既定の 8 フレームバケットは変えない。
- 信頼できる正解のある synthetic、long_lines/set、long_lines/set127_10 の 30 ページで、CER と出力は既定と同じだった。drill は正解が仮のため CER を判断できず、10/16 ページで出力が変わった。
- 幅 4 と幅 2 は long_lines/set の CER を 0.0000 から 0.0045 に悪化させたため、数値幅は公開せず exact だけを選べるようにした。
- `exact_frame_width = true` と `plan_cache_capacity = Some(n)`（`n > 0`）の併用は `InvalidConfig` で拒否する。exact 幅は固定形状 plan の形状キーを増やすため。
- 127 行ページの A/B はページ中央値 -32.0%、p95 -47.7%、認識 -41.8%、ピーク RSS -27.4%。
- `eval_bench` に `--exact-frame-width` を追加した。

## Definition of Done
- [x] 精度評価の結果を `docs/eval/` に記録する
- [ ] 設定を追加した場合は CHANGELOG と README を更新し、main にマージされる（CHANGELOG / README は更新済み、main へのマージ待ち）
