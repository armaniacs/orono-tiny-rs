# PBI: tract 検出器の推論を高速化する（専用スレッドプールと ReduceMax 書き換え）

## ユーザーストーリー
ライブラリ利用者として、既定の純 Rust ランタイム（tract）で 1 ページを速く処理したい。いまは検出器（Koume）の推論がページ処理時間の 9 割以上を占めている。しかもその推論は 1 コアだけで走り、長さ 2 の軸に対する `ReduceMax` に時間の約半分を使っているからだ。

## ビジネス価値
- ページあたりの処理時間の大半を占める検出段を短縮する。
- 公開 API・既定 feature・純 Rust ビルド・出力を変えずに、既存の利用者がそのまま恩恵を受けられる。

## BDD受け入れシナリオ

```gherkin
Scenario: 検出が速くなり、出力は変わらない
  Given 複数コアのホストで既定設定の OronoOcr を作る
  When synthetic の各ページを recognize する
  Then 検出の所要時間がベースラインよりノイズ幅を超えて短くなる
  And 認識テキストと行数はベースラインと全ページ一致する

Scenario: ロジットがビット単位で一致する
  Given 書き換え前の単一スレッド plan と、出荷する plan（書き換え後・4 スレッド）
  When 同じ入力で推論する
  Then text_logits の全要素がビット単位で一致する

Scenario: ライブラリ利用者のプロセス状態を汚さない
  When OronoOcr をロードして推論する
  Then tract のグローバル既定 executor は変更されない

Scenario: 純 Rust の既定ビルドを維持する
  When cargo build / cargo check --no-default-features を実行する
  Then C/C++ 依存なしで通る
```

## 受け入れ基準
- [x] `tract-linalg` の `multithread-mm` を `tract` feature 配下で有効化する（追加依存は純 Rust の rayon のみ）
- [x] 検出器 plan に `RunOptions.executor` で専用プールを持たせ、`set_default_executor` は呼ばない
- [x] スレッド数は `available_parallelism` を 1〜4 に収め、1 ならプールを作らない。プール生成に失敗した場合は単一スレッドで続行する
- [x] f32 の長さ 2 の軸に対する `Reduce<Max>` を、`Slice` 2 つと要素ごとの `Max` に書き換える
- [x] 書き換え前後・スレッド数違いで、ロジットがビット単位で一致することを実モデルで確認する
- [x] interleaved A/B で速度・ロード・RSS・CER・出力一致を記録する
- [x] 公開 API と `OronoConfig` に変更がない

## テスト戦略（t_wadaスタイル）

### 実モデル（ignored）
- `real_detector_tuning_keeps_logits_bit_identical`: 書き換え前の単一スレッド plan を基準に、書き換え後の単一スレッド plan・4 スレッド plan のロジットがビット単位で一致する。

### 単体（CI）
- `pairwise_max_rewrite_matches_reduce_max`: 小さな TypedModel で書き換え前後の出力がビット単位で一致し、`Reduce` ノードが残らない。
- `pairwise_max_rewrite_skips_other_reductions`: 長さ 2 以外の軸の Max と、Sum は書き換えない。
- `detector_thread_count_is_clamped_to_one_and_the_cap`、`single_thread_detector_has_no_private_pool`。

## 実装アプローチ
- **Red**: 書き換え関数とスレッド数決定関数のテスト、実モデルのビット一致テスト。
- **Green**: `load_detector` を「型付け → declutter → 書き換え → optimize」に分け、optimize を executor のスコープ内で実行する（tract-linalg の Apple 行列カーネル選択が executor のスレッド数を参照するため）。`into_runnable_with_options` で executor を plan に紐付ける。
- **Refactor**: 一時的に入れた演算別プロファイル用のテストは削除する。

## 見積もり
3 ストーリーポイント（調査の結果、当初の「マルチスレッド化」に ReduceMax 書き換えを追加）

## 技術的考慮事項
- 依存関係: 63（計測基盤）
- 判断の詳細と演算別の内訳は `docs/adr/0004-detector-inference-tuning.md` にまとめた。
- 認識器は既に行単位で 4 worker 並列なので、プールは検出器にだけ持たせる。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "fn load_detector\|fn rewrite_pairwise_max_reduces\|fn detector_executor" src/backend/tract.rs
```

確認済み（2026-12-15）: 変更前の検出器は `into_optimized().into_runnable()` で、既定の `Executor::SingleThread` のまま実行されていた。

### 落とし穴
- tract の `Executor::multithread` はプール生成に失敗すると panic する。ライブラリでは `rayon::ThreadPoolBuilder` で生成し、失敗したら単一スレッドに落とす。
- 書き換えで生じる `Slice` の中間テンソルの分、ピーク RSS が少し増える。

## 実測結果（2026-12-15）

`docs/eval/2026-12-15-tuning-round.md` §3 を参照。synthetic では、ページ中央値が 1362.3 ms から 423.3 ms（-68.9%）、検出中央値が 1293.1 ms から 349.2 ms（-73.0%）になった。出力は 10/10 ページ一致し、ピーク RSS は 691.7 MiB から 735.4 MiB（+6.3%）になった。

## Definition of Done
- [x] A/B 結果を `docs/eval/2026-12-15-tuning-round.md` に記録し、CHANGELOG を更新する
- [x] CI が通り main にマージされる
