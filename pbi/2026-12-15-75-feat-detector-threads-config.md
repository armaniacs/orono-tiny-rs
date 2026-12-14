# PBI: 検出器のスレッド数を設定できるようにする（`OronoConfig::detector_threads`）

## ユーザーストーリー
エンジンを 1 つだけ動かすライブラリ利用者として、空いているコアを検出に使いたい。いまは検出器のスレッド数が 4 で頭打ちになり、8 コアのホストでも残りのコアを使えないからだ。

## ビジネス価値
- Apple M1（P 4 + E 4）では、8 スレッドで検出が 7.4%、ページが 6.4% 短くなった。
- 既定値は変えないので、複数のエンジンを並べている利用者の挙動は変わらない。

## BDD受け入れシナリオ

```gherkin
Scenario: スレッド数を指定する
  Given OronoConfig::default().with_detector_threads(Some(8))
  When OronoOcr を生成して recognize する
  Then 検出器のプールは 8 スレッドで作られる
  And 認識テキストは既定設定と一致する

Scenario: 既定値は現行と同じ
  Given OronoConfig::default()
  Then detector_threads は None で、スレッド数は available_parallelism を 1〜4 に収めた値になる

Scenario: 1 を指定するとプールを作らない
  Given with_detector_threads(Some(1))
  Then 検出器は単一スレッドで動く

Scenario: 0 は不正な設定
  Given with_detector_threads(Some(0))
  When OronoOcr を生成する
  Then InvalidConfig が返る

Scenario: ort ランタイムでは拒否する
  Given ort ランタイムと with_detector_threads(Some(4))
  When OronoOcr を生成する
  Then InvalidConfig が返る（ort は intra_threads を使う）
```

## 受け入れ基準
- [ ] `OronoConfig` に `detector_threads: Option<usize>` と `with_detector_threads` を追加する（`#[non_exhaustive]` なので非破壊）
- [ ] `None` は現行の自動設定（上限 4）、`Some(n)` は n スレッドとする。`available_parallelism` を超える値を許すかを決めて doc に書く
- [ ] `Some(0)` と、ort との組み合わせは `InvalidConfig` にする（`plan_cache_capacity` と同じ方針）
- [ ] doc に計測値と、複数のエンジンを並べるときの注意（コアの過剰割り当て）を書く
- [ ] CHANGELOG と README の設定一覧を更新する

## テスト戦略（t_wadaスタイル）

### 単体（CI）
- 設定値からスレッド数を決める関数の表駆動テスト（None、Some(1)、Some(8)、Some(0)）。
- ort と組み合わせたときの検証エラー。

### 実モデル（ignored）
- スレッド数 1、4、8 で検出器のロジットがビット一致すること（ADR 0004 の検証と同じ方法）。

## 実装アプローチ
- **Red**: 設定の検証とスレッド数決定のテスト。
- **Green**: `load_detector` にスレッド数を渡せるようにする。`detector_thread_count` を設定値を受け取る形に広げる。
- **Refactor**: `intra_threads` との説明の重複を整理する。

## 見積もり
2 ストーリーポイント

## 技術的考慮事項
- 依存関係: なし。PBI-76（パイプライン）と組み合わせると、検出と認識が CPU を取り合う。パイプラインで使うときの推奨値は PBI-76 で測る。
- 既定の上限 4 は今回は上げない。上限は、1 プロセスで複数のエンジンを動かす利用者のための値（ADR 0004）。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "DETECTOR_MAX_THREADS\|fn detector_thread_count\|fn load_detector\b" src/backend/tract.rs
grep -n "intra_threads\|plan_cache_capacity" src/config.rs
```

確認済み（2026-12-15）: `DETECTOR_MAX_THREADS = 4`、`detector_thread_count` は `available.clamp(1, 4)`。

## 実測結果（2026-12-15）
`docs/eval/2026-12-15-perf-round2-spike.md` の H2: 単体ベンチで 4 → 8 スレッドが 340.1 → 316.8 ms（DyReLU 書き換え後は 243.4 → 219.7 ms）。synthetic の A/B でページ中央値 -6.4%、検出中央値 -7.4%、出力一致 10/10。

## Definition of Done
- [ ] CHANGELOG と README を更新する
- [ ] CI が通り main にマージされる
