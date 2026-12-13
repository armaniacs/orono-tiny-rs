# PBI: 分割チャンクでの無駄なバケットパディング削減

## レビュー指摘

- `R-10`（Suggestion #7）: mixed グループが並列度で分割されると、末尾の 1 行チャンクもバケット幅へパディングされる（`src/recognize/mod.rs:112-117`）。旧実装の単独行は常に元フレーム数で推論していたため、その行だけ計算量が増える。
- また `mixed_frames` を保持してまとめた意味が `n > parallelism` では失われ、分割後のチャンクでバケット利得が薄まる。

## ユーザーストーリー

ライブラリメンテナとして、1 行だけのチャンクが不要にバケット幅までパディングされないようにしたい、なぜなら行数が少ない頁や端数チャンクで、削減したはずの計算を無駄に増やしているから

## ビジネス価値

- 端数チャンクの推論テンソルを最大 7 フレーム分（112 px）小さくでき、長行頁の推論時間・メモリがわずかに改善する
- テキストは完全不変（CTC は元フレーム数まで復号するため）。confidence は入力幅の変化により PBI-25 の実測範囲（最大 `3.84e-2`）で変わり得る
- 測定方法: `RecordingBackend` で端数チャンクの `frames` が原フレーム数になること＋出力一致、`eval_bench` で認識時間が悪化しないこと

## BDD受け入れシナリオ

```gherkin
Scenario: 単独行チャンクは元フレーム数で推論される
  Given mixed バケットのグループが並列度で分割され、末尾チャンクが 1 行になる頁がある
  When  認識する
  Then  その行のリクエスト frames がバケット幅ではなく元フレーム数であり、テキストは変わらない

Scenario: 複数行チャンクはバケット幅を維持する
  Given 同一バケットのチャンク長が 2 以上である
  When  認識する
  Then  frames はバケット幅のままで、1 回のバッチにまとまる

Scenario: 計画キャッシュの thrash が増えない
  Given 行長がばらつく 20 行の頁がある
  When  認識を複数回繰り返す
  Then  推論計画の再構築（concretize）が現行より増えない
```

## 受け入れ基準

- [x] チャンク長 1 のときは `frames = crop.frames`（バケットでない）をリクエストに使う
- [x] チャンク長 2 以上では現行どおりバケット幅を使う
- [x] テキストは完全一致する。confidence は fake backend でビット一致、実モデルでは PBI-25 の許容差 `5e-2` 以内であることを PBI-25 テストで担保する
- [x] 呼び出しを記録するテスト用バックエンドで端数チャンクの `frames` を検証するテストを追加
- [x] `eval_bench` の認識中央値が悪化しない（参考値、交互 A/B）
- [x] 公開 API・`OronoConfig` に変更なし
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 合成 10 頁の CER 一致と認識時間の比較（`examples/eval_bench`）

### 統合テスト

- `RecordingBackend` で並列度 4・mixed 5 行の頁を認識し、チャンク `(2,2,1)` のうち 1 行チャンクの `frames` が原フレーム数であることを表明
- 同一入力で `frames` のみを変えた比較テスト（出力一致）

### 単体テスト

- チャンク長に応じた `frames` 選択の純関数テスト（1 / 2 / mixed でない場合）
- バケット幅と原フレーム数が等しい場合（境界）に差が出ないこと

## 実装アプローチ

- **Outside-In**: 端数チャンクの `frames` を検証するテストを Red で書き、現行がバケット幅になっていることを確認
- **Red-Green-Refactor**: チャンク単位の `frames` 決定を純関数に切り出し → 呼び出し側を置換
- **リファクタリング**: `batch_jobs` の型（orientation, frames, members）に意味が増えるため、タプルを小構造体にして意図を明示する

## 見積もり

2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: PBI-25（実モデル等価性テストがある状態で最適化する）
- テスタビリティ: `RecordingBackend` が `(orientation, batch, frames, x.len())` を記録済みでそのまま使える
- 非機能要件: 原フレーム数をキーに使うとバケットより種類が増え、`MAX_PLAN_CACHE_ENTRIES = 16` の FIFO で `concretize` が増える可能性がある。**計測して採用可否を決める**（悪化するなら 1 行チャンクでもバケットを使う現状維持とし、その理由をコメントに残す）
- PBI-22 の in-flight 上限計算が `frames` 依存のため、本 PBI 適用後に式を再確認する

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# チャンク決定と mixed 判定を確認
sed -n '86,122p' src/recognize/mod.rs
# 計画キャッシュの容量とキーを確認
grep -n "MAX_PLAN_CACHE_ENTRIES\|struct PlanKey" -A 8 src/backend/tract.rs
# 既存の呼び出し記録テストを確認
grep -n "varying_frame_lengths_share_a_bucket" -A 25 src/recognize/mod.rs
```

確認済み（2026-12-13）: `chunk_size = min(max_batch_size, parallel_chunk_size)`、`parallel_chunk_size` は mixed かつ `n <= parallelism` のときのみ `n`。計画キャッシュは 16 エントリ FIFO。

### 実装手順

1. 端数チャンクの `frames` を検証するテストを追加し、現行でバケット幅になることを確認（Red）。
2. `fn chunk_frames(bucket: usize, member_count: usize, crop_frames: &[usize]) -> usize` のような純関数で `member_count == 1` のとき原フレーム数を返す（単体テスト付き）。
3. `batch_jobs` 構築時にチャンク単位で `frames` を決める（グループ単位ではなくチャンク単位に持つ）。
4. 出力一致・計画キャッシュの再構築回数・認識時間を計測する。

### 落とし穴

- `RecognizerBatch.frames` と packed の長さ・`validate_kibinago_logits_shape` の `length` は必ず一致させる。片方だけ変えると shape 検証で落ちる。
- グループ単位のキー（`groups`）とチャンク単位の `frames` を混同しない。グループはバケットのまま、チャンクだけ原フレーム数にし得る。
- デコードは `steps.min(original_frames)` のため、`frames == original_frames` でも結果は同じ。この不変条件をテストで確認する。
- 計画キャッシュの効果が薄れる場合は、原フレーム数を使う条件を「チャンク長 1 かつ `crop.frames` が既にキャッシュ済み」などに絞る。

## 実装結果（2026-12-13）

- 本番コード: `src/recognize/mod.rs`
- グループ分割後の各チャンクについて、チャンク長 1 のときは `crop.frames`（元のフレーム数）、2 以上ではバケット幅を `RecognizerBatch.frames` に使うようにした。`append_padded_crop` のパディング幅と `max_request_bytes` の見積もりも同じ値を使う。
- バッチ構成（どの行を同じリクエストに入れるか）は変えていない。CTC は `steps.min(original_frames)` で復号するため、テキストは不変。
- テスト `single_line_chunks_use_exact_frames_without_changing_text`:
  - 同一バケット（32）で元フレーム数が異なる 5 行、並列度 4 → チャンク `(2,2,1)`。
  - 単一行チャンクの `frames < 32` かつ Exact グループのフレーム数と一致することを表明。
  - fake backend で Bucket と Exact の全行テキスト・confidence ビットが一致することを表明（実モデルは PBI-25 の `5e-2` 許容差を参照）。
- 計画キャッシュ: この頁のキー `(orientation, batch, frames)` は Bucket 実行で 2 種類（複数行バケット＋単一行の原フレーム数）。単一行キーは Exact 実行でも使われる形状で、キー数は変更前と同じ 2 種類。新形状の初回 concretize は最大 1 回/頁。
- PBI-26 の不変性テストは、本 PBI の意図的な変更に合わせて「frames 集合が並列度に依存しない」から「複数行チャンクはバケット幅、単一行は原フレーム数になり得る」へ更新した。テキストは不変。confidence は fake backend でビット一致、実モデルでは PBI-25 の範囲で変わり得る。
- 認識時間（`eval-local/synthetic/mixed` 2 頁、release、warmup 1 / runs 3、3 回の中央値）: 変更前 62.2 ms → 変更後 62.4 ms（+0.3%、測定誤差）。CER は 0.41% で不変。
- 検証: `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` / `cargo check --no-default-features`。

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする
- [x] 計画キャッシュ再構築回数と認識時間の計測結果が PBI または eval レポートに記録されている
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
