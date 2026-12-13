# PBI: 設計書・`max_batch_size` 説明と実装の整合（バケット／デコード prefix／並列 API）

## レビュー指摘

- `R-05`（Suggestion #2）: `docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md` が実装と矛盾する。
  - `:85`「同一 `(orientation, frames)` の行を最大 `batch = 32` でまとめて推論する」→ 実際は `(orientation, 8 フレームバケット)` かつ `batch = min(max_batch_size, ceil(n/並列度))`。
  - `:80`「デコード時は先頭 `frames` ステップを使用」→ 実際は**元の行**のフレーム数 prefix。
  - `:110-123` の trait 定義に `recognizer_parallelism` / `run_recognizer_batches` / `RecognizerBatch` が無い。
- `R-06`（Suggestion #3）: `src/config.rs:13` の「Maximum number of same-shape line crops」はパディング後形状の意味に変わった。
- `AGENTS.md` が設計書を一次資料と指定しているため、乖離は実装者・AI エージェントの誤読を招く。

## ユーザーストーリー

ライブラリメンテナおよび新規参加者として、一次資料である設計書を読んで実装を誤解したくない、なぜなら設計書と実装が食い違うと、誤った前提で改修・レビュー・自動化が行われるから

## ビジネス価値

- 設計書・rustdoc・CHANGELOG が実装の現在地を示し、レビュー指摘 R-01〜R-13 のような「ドキュメントと実装の乖離」を再発させない
- 測定方法: 設計書の記述とコードの対応を grep で照合できる状態にする

## BDD受け入れシナリオ

```gherkin
Scenario: 設計書のグルーピング記述が実装と一致する
  Given 設計書 §2.3 と src/recognize/mod.rs を読む
  When  グループ化キーとバッチ上限の記述を照合する
  Then  (orientation, 8 フレームバケット) と min(max_batch_size, ceil(n/並列度)) が書かれている

Scenario: デコード prefix の記述が実装と一致する
  Given 設計書の logits 説明を読む
  When  steps.min(original_frames) の実装と照合する
  Then  「元の行のフレーム数までをデコードする」と書かれている

Scenario: rustdoc がバケット後の形状を説明する
  Given OronoConfig::max_batch_size の rustdoc を読む
  When  「same-shape」の意味を確認する
  Then  同一バケット形状へパディングされ、元の行長は異なってよいと理解できる
```

## 受け入れ基準

- [x] 設計書の logits 説明を「元フレーム数の prefix をデコードする（`steps.min(original_frames)`）」へ修正
- [x] 設計書のグルーピング記述を「`(orientation, 8 フレームバケット)` を `min(max_batch_size, ceil(グループ行数 / 並列度))` 単位で推論する」へ修正
- [x] 設計書の `InferenceBackend` に `recognizer_parallelism` / `run_recognizer_batches` / `RecognizerBatch` を追記
- [x] `src/config.rs` の `max_batch_size` doc を「同一バケット形状（元行長は異なってよい）の最大行数」へ更新
- [x] PBI-21 のピークメモリ推定式と PBI-22 の上限（256 MiB、係数 6）を設計書と CHANGELOG に反映
- [x] 既存の決定記録を消さず、実装に合わせた記述へ更新（PBI-21/PBI-22 の節を参照）
- [x] `cargo doc --no-deps` が警告なく通る（doc 変更がある場合）

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- なし（ドキュメント整合が対象）

### 統合テスト

- 記述の照合スクリプトは作らない。代わりに PR レビューで `grep` 照合結果を貼る

### 単体テスト

- なし。ただし `src/config.rs` の doc 変更が `cargo doc` を壊さないことを確認する

## 実装アプローチ

- **Outside-In**: 設計書の該当行とコードの対応表を作り、食い違いを列挙してから編集
- **Red-Green-Refactor**: 該当なし（ドキュメント）。ただし CHANGELOG の記述と実装の一致は確認する
- **リファクタリング**: 設計書の §2.3 が長くなりすぎる場合は「グループ化」小節へ分割

## 見積もり

2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: PBI-21（推定式）、PBI-22（上限の実装値）— 両方の記述を反映してから整合を取る
- テスタビリティ: ドキュメントのみ。行番号は編集でずれるため、節名で参照する
- 非機能要件: 文字コードは UTF-8 / LF を維持し、既存の表記（全角括弧・`=>`・`→`）に合わせる

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# 設計書の旧記述を確認
sed -n '76,86p' docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md
sed -n '108,124p' docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md
# 実装側の真実を確認
grep -n "FRAME_BUCKET_SIZE\|frame_bucket\|parallel_chunk_size" src/recognize/mod.rs
grep -n "steps.min(original_frames)" src/recognize/mod.rs
grep -n "fn recognizer_parallelism\|fn run_recognizer_batches" src/backend/mod.rs
# config の doc
sed -n '9,18p' src/config.rs
```

確認済み（2026-12-13）: 設計書 `:80` は「先頭 `frames` ステップ」、`:85` は「同一 `(orientation, frames)`、最大 `batch = 32`」。`src/config.rs:13` は「same-shape」。実装はバケット＋並列度依存チャンク＋元フレーム prefix。

### 実装手順

1. 設計書の該当3箇所と `src/config.rs:13` を実装に合わせて書き換える。
2. PBI-21 の推定式と PBI-22 の上限値を CHANGELOG または設計書 §2.3 に追記する。
3. `cargo doc --no-deps` と `cargo test --doc` を実行し、doc のビルドを確認する。

### 落とし穴

- 設計書は過去の意思決定の記録でもある。削除ではなく「実装結果（日付）」として追記する運用が本リポジトリの既存 PBI と整合する。
- 行番号で参照すると編集でずれる。以後の PBI からは節名・見出しで参照する。
- 数値（`FRAME_BUCKET_SIZE=8`、`VOCAB_SIZE=8708`）はコードから再確認し、推測で書かない（AGENTS.md の「事実と推測を混ぜない」）。
- `max_batch_size` に新しい上限を設ける話（PBI-22 で見送った事項）と混同しない。本 PBI は記述の整合のみ。

## 実装結果（2026-12-13）

- `docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md` §2.3:
  - logits のデコード範囲を「元の行のフレーム数 prefix（`steps.min(original_frames)`）」へ修正。
  - グルーピングを `(orientation, 8 フレームバケット)` と `min(max_batch_size, ceil(グループ行数 / 認識器並列度))` へ修正し、mixed グループで行数が並列度以下の場合は分割しない例外を明記。inflight 上限（256 MiB、係数 6）も追記。
- 同 §3.1: `RecognizerBatch`、`recognizer_parallelism`、`run_recognizer_batches` を追記し、inflight の計算と eval §10.6 を参照。`inflight` は 1 未満にならないため、単一リクエストが予算を超える場合は上限できないことも明記。
- `src/config.rs`: `max_batch_size` の rustdoc をバケット形状基準へ更新し、256 MiB の inflight 予算と係数 6 を追記。
- `CHANGELOG.md`: PBI-22 の同時実行上限と、PBI-20 の不整合 crop エラー化を追記。
- 照合: `grep -n "先頭 \`frames\`\|同一 \`(orientation, frames)\`"` が設計書にヒットしないこと、`cargo doc --no-deps` / `cargo test --doc` が通ることを確認。

## Definition of Done

- [x] 全BDDシナリオがドキュメント上で満たされている（照合結果を PR に記載）
- [x] `cargo doc --no-deps` / `cargo test --doc` が通る
- [x] コードレビュー完了
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
