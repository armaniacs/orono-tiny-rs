# PBI: 並列度・バッチ構成に対する認識結果の不変性テスト

## レビュー指摘

- `R-09`（Suggestion #6）: 並列度によりバッチ構成が変わるが、出力の独立性（パディング幅は各行のバケットで一意）を直接固定するテストが無い。既存テストは特定の並列度での呼び出し回数のみを表明する（`src/recognize/mod.rs:489` 付近）。

## ユーザーストーリー

ライブラリメンテナとして、スレッド数やバッチ分割を変えても認識結果が変わらないことをテストで固定したい、なぜなら並列化は環境依存の設定であり、出力が環境で変わると再現性が失われるから

## ビジネス価値

- 「出力は `recognizer_parallelism` と `max_batch_size` に依存しない」という設計不変条件を機械的に担保する
- 将来バケット幅・チャンク戦略・グローバルなバッチ正規化などを変更した際の安全網になる
- 測定方法: 同一入力に対し `(parallelism, max_batch_size)` の組み合わせを変えてテキストと confidence の完全一致を確認

## BDD受け入れシナリオ

```gherkin
Scenario: 並列度を変えても出力が完全一致する
  Given 縦横混在・行長混在の 8 行の頁がある
  When  並列度 1 と 4 でそれぞれ認識する
  Then  行順・テキスト・recognition_confidence が全行で完全一致する

Scenario: max_batch_size を変えても出力が完全一致する
  Given 同じ頁がある
  When  max_batch_size 1 と 32 でそれぞれ認識する
  Then  行順・テキスト・recognition_confidence が全行で完全一致する

Scenario: バケット幅は複数行チャンクで維持される
  Given mixed グループが並列度で分割される頁がある
  When  並列度 1 と 4 で認識する
  Then  複数行チャンクの frames はバケット幅のままで、単一行チャンクは原フレーム数になり得る
```

## 受け入れ基準

- [x] 同一入力で `(parallelism=1,2,4) × (max_batch_size=1,32)` の組み合わせを比較するテストを追加する
- [x] テキストは完全一致、confidence は `f32` のビット一致（`to_bits()`）で表明する
- [x] 複数行チャンクの `frames` がバケット幅であることを表明する（単一行チャンクは PBI-29 により原フレーム数になり得る）
- [x] テストがスレッドスケジューリングに依存してフレークしない（呼び出し順ではなく集合として比較する）
- [x] 公開 API・出力仕様に変更なし
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 合成 10 頁を `parallelism` 違いの 2 構成で処理し、全行一致（`eval_bench` 相当。任意）

### 統合テスト

- `RecordingBackend` の `parallelism` フィールドを使い、上記の組み合わせで `recognize_detected` の結果を比較
- `RecordingBackend` の `calls` は `Mutex<Vec<...>>` で挿入順が不定になり得るため、比較はソートまたは多重集合で行う

### 単体テスト

- `frame_bucket` が並列度やグループ構成に依存しないこと（既存テストの拡張）
- 同一バケットの行が別チャンクへ分かれても `bucket_frames` が同じであること

## 実装アプローチ

- **Outside-In**: 並列度違いの一致テストを Red で書く（現行実装でも通るはず。通らなければ実装バグとして切り分け）
- **Red-Green-Refactor**: 不一致が出た場合はパディング幅・`steps.min(original_frames)`・チャンク境界を順に切り分ける
- **リファクタリング**: 不変条件を `recognize_lines` の doc comment に1段落で明記する

## 見積もり

2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし（PBI-25 と独立。PBI-25 は実モデル、本 PBI は fake backend）
- テスタビリティ: `RecordingBackend` に `parallelism` があり、`max_batch_size` は `engine(backend, n)` で注入できる
- 非機能要件: テスト実行時間は fake backend のため数ミリ秒

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# 並列度・バッチサイズの決定箇所を確認
sed -n '74p;107,122p' src/recognize/mod.rs
# 既存テストが並列度違いの一致を見ていないことを確認
grep -n "parallelism: [0-9]" src/recognize/mod.rs
# テスト用 engine ヘルパを確認
grep -n "fn engine" -A 10 src/recognize/mod.rs
```

確認済み（2026-12-13）: `parallelism` は `backend.recognizer_parallelism().max(1)`（`:74`）、チャンクは `:112-117`。テストで `parallelism: 4` は使われているが、同一入力の並列度違い比較は無い。

### 実装手順

1. 並列度 1 / 4 で同一入力の出力を比較するテストを追加し、現行でパスすることを確認する（Green から開始）。
2. `max_batch_size` 1 / 32 の組み合わせも追加する。
3. リクエストの `frames` を検査するテストを追加する（複数行チャンクはバケット幅、単一行チャンクは原フレーム数になり得る。PBI-29 参照）。
4. `recognize_lines` の doc comment に不変条件を追記する。

### 落とし穴

- `RecordingBackend` の `calls` は `Mutex` への挿入順に依存するため、実行順のまま `assert_eq!` するとフレークする（現行は既定 `run_recognizer_batches` が直列なので偶然安定しているだけ）。
- confidence のビット一致（`f32::to_bits()`）は **fake backend 限定**の要求。実モデルではバッチサイズごとに GEMM カーネルが変わり得るため、実モデルの並列度比較は PBI-25 の 1e-5 許容差を使う。混同すると偽陽性のフレークになる。
- confidence の比較は `f32::to_bits()` まで求めてよい（fake backend は同一入力から同一 logits を返すため）。丸め差が出た場合は実装の非決定性を疑う。
- 比較対象に `polygon` / `quad` を含めると整流パイプラインの差で失敗し得る。比較はテキストと confidence に限定する。
- `parallelism` は `recognizer_parallelism()` 経由であるため、`RecordingBackend::default()`（0）が `max(1)` で 1 になる点に注意。

## 実装結果（2026-12-13）

- 本番コード変更なし。`src/recognize/mod.rs` のテストのみ。
- `ContentAddressedBackend` を追加。トークンをバッチ内スロットではなく各ラインの入力値の合計から決めるため、ゼロパディングを除いて内容が同じなら、バケット幅・バッチ構成が変わっても同じ出力になる。
- `output_is_invariant_to_parallelism_and_max_batch_size` を追加。`(parallelism=1,2,4) × (max_batch_size=1,32)` の 6 構成で以下を比較:
  - 行順・テキストの完全一致
  - `recognition_confidence.to_bits()` のビット一致
  - リクエストに現れる `frames` が、複数行チャンクではバケット幅（8 の倍数）であること
- 2026-12-13 追記: PBI-29 で単一行チャンクが原フレーム数を使うようになったため、「frames 集合が並列度に依存しない」から「複数行チャンクはバケット幅」へ緩和した。テキスト・confidence の不変性は維持している。
- フレーク確認: 対象テストを 3 回連続実行して全てパス。全体は 116 passed / 7 ignored。

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（統合/単体）
- [x] テストを 3 回以上連続実行してフレークしないことを確認
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
