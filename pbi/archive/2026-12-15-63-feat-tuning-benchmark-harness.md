# PBI: チューニング前後を同条件で比較できる A/B 計測基盤を用意する

## ユーザーストーリー
メンテナとして、チューニング候補のバイナリとベースラインのバイナリを同じ条件で交互に測りたい。単発の計測は外部負荷で数 % 揺れ、PBI-18/62 では改善の有無を判断できなかったからだ。速度・ロード時間・ピーク RSS・CER・出力一致を 1 回の実行でまとめて記録したい。

## ビジネス価値
- PBI-64〜68 の採否を、ノイズ幅と比べた実測で判断できる。
- ピーク RSS を手作業の `/usr/bin/time -l` ではなく、再現可能な手順で記録できる。

## BDD受け入れシナリオ

```gherkin
Scenario: 2 つの eval_bench バイナリを交互に計測する
  Given ベースラインと候補の eval_bench リリースバイナリ
  When scripts/bench_ab.py を rounds=N で実行する
  Then 各ラウンドで両方が 1 回ずつ、順序を交互に入れ替えて実行される
  And load_ms・ページ中央値・p95・detect/recognize 中央値・ピーク RSS の中央値が並んだ比較表が出る
  And 全ページの認識テキストと行数が一致したかどうかが出る

Scenario: 同じバイナリ同士でノイズ幅を測る
  Given base と cand に同じバイナリを指定する
  When bench_ab.py を実行する
  Then 出力は全ページ一致し、指標の差がそのホストのノイズ幅として記録される
```

## 受け入れ基準
- [x] `scripts/bench_ab.py` が interleaved A/B、`/usr/bin/time` によるピーク RSS 取得、出力一致判定を行う
- [x] 生 JSON は `--out-dir`（`eval-local/` 配下、gitignore 対象）に残り、コミットされない
- [x] base 同士の計測でノイズ幅を実測し、`docs/eval/2026-12-15-tuning-round.md` に記録する
- [x] ベースライン（0.2.0 / 27d1129）の速度・ロード・RSS・CER を同ファイルに記録する

## テスト戦略（t_wadaスタイル）

### E2E
- base 同士の A/B を synthetic で実行し、出力一致が 10/10 になること。

### 単体
- 計測スクリプトは example 外の補助ツールであり、Rust のテスト対象外。上記 E2E で確認する。

## 実装アプローチ
- **Red**: 既存の eval_bench は単発実行のみで、RSS と出力一致が取れない。
- **Green**: eval_bench を `--include-text` で呼び、JSON と `/usr/bin/time` 出力を集計するスクリプトを追加する。
- **Refactor**: macOS（`-l`、バイト）と GNU（`-v`、KiB）の RSS 表記差を吸収する。

## 見積もり
3 ストーリーポイント

## 技術的考慮事項
- 依存関係: なし
- ステージ内訳（letterbox・推論・PSE など）を公開 API 経由で取る手段はない。公開 API を増やさないため、内訳は必要になった PBI で ignored テストかローカル計測として取る。
- `[profile.release]` は下流利用者のビルドに効かないので、計測条件として既定のまま固定する。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "load_ms\|median_ms\|predicted_text" examples/eval_bench/metrics.rs
```

確認済み（2026-12-15）: eval_bench の JSON は `load_ms`、`overall.{median_ms,p95_ms,mean_cer}`、`pages[].{detect_ms,recognize_ms,line_count,predicted_text}` を持つ（`predicted_text` は `--include-text` 時のみ）。

### 落とし穴
- 実スキャン画像に `--include-text` を使うと、生 JSON に本文が残る。`--out-dir` は必ず `eval-local/` 配下にする。

## 実測結果（2026-12-15）

`docs/eval/2026-12-15-tuning-round.md` §1〜§2 を参照。

## Definition of Done
- [x] スクリプトと評価記録をコミットし、PR の CI が通る
