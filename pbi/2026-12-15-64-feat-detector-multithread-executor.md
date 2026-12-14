# PBI: tract 検出器をマルチスレッドで実行する

## ユーザーストーリー
ライブラリ利用者として、既定の純 Rust ランタイム（tract）でも 1 ページを速く処理したい。いまは検出器（Koume）の推論が 1 コアだけで走り、ページ処理時間の 9 割以上を占めているからだ。

## ビジネス価値
- ページあたりの処理時間の大半を占める検出段を短縮する。
- 公開 API・既定 feature・純 Rust ビルドを変えずに、既存利用者がそのまま恩恵を受けられる。

## BDD受け入れシナリオ

```gherkin
Scenario: 検出器が複数スレッドで推論する
  Given 複数コアのホストで既定設定の OronoOcr を作る
  When 1 ページを recognize する
  Then 検出の所要時間がベースラインよりノイズ幅を超えて短くなる
  And 認識テキストと行数はベースラインと全ページ一致するか、CER が全カテゴリで悪化しない

Scenario: ライブラリ利用者のプロセス状態を汚さない
  Given 利用者が自分で tract を使っている
  When OronoOcr をロードして推論する
  Then tract のグローバル既定 executor は変更されない

Scenario: 純 Rust の既定ビルドを維持する
  When cargo build / cargo check --no-default-features を実行する
  Then C/C++ 依存なしで通る
```

## 受け入れ基準
- [ ] `tract-linalg` の `multithread-mm` feature を `tract` feature 配下で有効化する（追加依存は純 Rust の rayon のみ）
- [ ] 検出器 plan に `RunOptions.executor` で専用プールを持たせ、`set_default_executor` は呼ばない
- [ ] スレッド数は `available_parallelism` を上限付きで使い、1 コアなら単一スレッド実行にする
- [ ] interleaved A/B で速度・ロード・RSS・CER・出力一致を記録する
- [ ] 公開 API と `OronoConfig` に変更がない

## テスト戦略（t_wadaスタイル）

### E2E / 実モデル（ignored）
- 実ページで単一スレッドとマルチスレッドの検出出力（quad・polygon・score）が一致すること。

### 単体
- スレッド数を決める関数の境界（1 コア、上限超過）。

## 実装アプローチ
- **Red**: スレッド数決定関数のテストと、実モデルでの単一 / 複数スレッド出力一致テスト。
- **Green**: `load_detector` で `multithread_tract_scope` の中で optimize し（Apple の行列カーネル選択が executor のスレッド数を参照するため）、`into_runnable_with_options` で executor を plan に紐付ける。
- **Refactor**: 認識器への適用は A/B を取ってから判断する（認識は既に 4 worker 並列）。

## 見積もり
3 ストーリーポイント

## 技術的考慮事項
- 依存関係: 63（計測基盤）
- `tract-core-0.23.11/src/plan.rs` の `exec_plan_with_eval` は plan に executor があると `multithread_tract_scope` で包んで実行する。スレッドローカルの上書きなので、グローバル既定は変わらない。
- int8 の行列積は整数累積なので、スレッド分割で結果が変わらない見込みだが、推測で済ませず実測の出力一致で確かめる。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "into_runnable\|into_optimized" src/backend/tract.rs
grep -n "multithread-mm" ~/.cargo/registry/src/*/tract-linalg-0.23.11/Cargo.toml
```

確認済み（2026-12-15）: 検出器は `into_optimized().into_runnable()` で既定（`Executor::SingleThread`）のまま実行されている。

### 落とし穴
- `OronoOcr` のインスタンスごとにプールを作るため、多数インスタンスを作る利用者ではスレッドが増える。上限を設けておく。
- 認識の 4 worker と同時に走るわけではない（検出と認識は逐次）が、利用者が複数スレッドから別インスタンスを回すと過剰購読になり得る。

## Definition of Done
- [ ] A/B 結果を `docs/eval/2026-12-15-tuning-round.md` に記録し、CHANGELOG を更新する
- [ ] CI が通り main にマージされる
