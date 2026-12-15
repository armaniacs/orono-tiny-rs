# PBI: tract の演算別プロファイラを ignored テストとして残す

## ユーザーストーリー
メンテナとして、検出器と認識器の推論時間を演算別・ノード別にいつでも測りたい。第 2 チューニングラウンドの改善候補（PBI-72、73、79）は、どれもこの内訳から見つかった。しかし ADR 0004 の調査で使ったプロファイラはリポジトリに残っておらず、毎回書き直していたからだ。

## ビジネス価値
- 後続の高速化 PBI が、書き換え前後の内訳を同じ方法で比べられる。
- tract を更新したときに、どの演算の時間が変わったかをすぐ確かめられる。

## BDD受け入れシナリオ

```gherkin
Scenario: 検出器の演算別内訳を出す
  Given ORONO_MODELS_DIR に公式モデルがある
  When 検出器のプロファイルテストを --ignored --nocapture で実行する
  Then 演算の種類ごとの平均時間とノード数、上位ノードの名前と時間が表示される

Scenario: 認識器のシンボリック plan と固定形状 plan を比べる
  Given ORONO_MODELS_DIR に公式モデルがある
  When 認識器のプロファイルテストを実行する
  Then 同じ入力でのシンボリック plan と固定形状 plan の内訳が並んで表示される

Scenario: 通常の CI には影響しない
  When cargo test を実行する
  Then プロファイルテストは ignored として実行されない
```

## 受け入れ基準
- [x] `src/backend/tract/profile.rs`（テスト専用の子モジュール）に、`SimpleState::run_plan_with_eval` で演算ごとの時間を集計する補助関数を置く
- [x] 検出器（採用済みの構成）と認識器（シンボリック、固定形状）のプロファイルを `#[ignore]` テストで出せる
- [x] スレッド数は環境変数 `ORONO_PROFILE_THREADS` で変えられる（検出器のみ）
- [x] 入力は決定的な疑似乱数で、実画像を必要としない
- [x] `cargo test`、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check` が通る

## テスト戦略（t_wadaスタイル）

### 実モデル（ignored）
- `profile_detector_ops`: 上位の演算と合計時間を出力する。各ノードの時間の和がウォール時間を超えないことだけを確認する。
- `profile_recognizer_symbolic_vs_concretized`: 縦横 × 数形状で両 plan の内訳を出す。

### 単体（CI）
- 集計関数を小さな TypedModel（Add 1 ノードなど）で実行し、ノード数と演算名を数えられること。

## 実装アプローチ
- **Red**: 小さなモデルでの集計関数のテスト。
- **Green**: 試作（`eval-local/perf2/spike.patch` の `spike_profile.rs`）の `profile_run` と `print_prof` を整理して移す。
- **Refactor**: 出力形式を `docs/eval/` に貼りやすい表にそろえる。

## 見積もり
2 ストーリーポイント

## 技術的考慮事項
- 依存関係: なし（PBI-72、73 の確認に使う）
- 計測値はホストの負荷に左右される。結論は必ず `scripts/bench_ab.py` の interleaved A/B で確かめる。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "run_plan_with_eval\|pub fn eval" ~/.cargo/registry/src/*/tract-core-0.23.11/src/plan.rs
```

確認済み（2026-12-15）: `tract_core::plan::{eval, SimpleState}` は公開されていて、`run_plan_with_eval` のクロージャで `eval` を包めばノードごとに計測できる。

### 落とし穴
- 1 回目の実行はウォームアップとして集計から外す。
- 検出器の plan には executor が付いている。`run_plan_with_eval` は executor のスコープ内で評価するので、スレッド数の効果も内訳に表れる。

## 実測結果（2026-12-15）
`docs/eval/2026-12-15-perf-round2-spike.md` の H1、H3 はこの方法で計測した。

## Definition of Done
- [x] CI が通り main にマージされる
