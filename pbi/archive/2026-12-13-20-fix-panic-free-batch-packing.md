# PBI: バッチ詰め直しのパニックフリー化（不変条件破壊を `OronoError` で返す）

## レビュー指摘

- `R-03`（code review 2026-12-13 / Critical #3）: `append_padded_crop` の水平パスが `crop.data[start..start + source_width]` でスライス範囲外パニックを起こし得る。旧実装は `extend_from_slice` だったため、サイズ不整合は後段の shape 検証で `OronoError` になっていた。
- 本リポジトリは「ワーカーパニックを `OronoError` に変換する」方針を明示している（`src/parallel.rs:19-59`、`src/recognize/mod.rs` の `recognizer_panic_becomes_an_error_without_crashing_the_process`）が、詰め直し処理だけが方針外にある。

## ユーザーストーリー

`pdfukei` メンテナとして、内部の RectifiedLine 不変条件が将来崩れてもプロセスを落とさず `OronoError` で受け取りたい、なぜならパニックは利用側プロセス（バッチ処理・GUI スレッド）の境界を越えて unwind し得るから

## ビジネス価値

- 内部不変条件（`data.len() == frames * 16 * 64`）の破壊が「プロセス abort / unwind」ではなく「回復可能なエラー」になる
- 出力・性能・公開 API は完全に不変（正常系は現行と同一バイト列）
- 測定方法: 既存の縦横パディングテストの一致＋新規の不整合テストで `OronoError` を確認

## BDD受け入れシナリオ

```gherkin
Scenario: 不整合な crop がパニックではなくエラーになる
  Given frames=2 だが data.len() が 2*16*64 でない RectifiedLine がある
  When  横書きとしてバッチへ詰め直す
  Then  スライス範囲外パニックを起こさず OronoError::Inference が返る

Scenario: 正常な crop のテンソルは現行と完全一致する
  Given 縦書き・横書きそれぞれ正常な RectifiedLine がある
  When  バケット幅へ詰め直す
  Then  出力スライスは現行実装とバイト単位で一致する

Scenario: バケット幅が元フレーム数より小さい入力でも安全に失敗する
  Given frames=40 の crop を bucket_frames=32 で詰め直そうとする
  When  詰め直しを行う
  Then  過剰長の crop は OronoError として扱われ、部分的なテンソルを後段へ渡さない
```

## 受け入れ基準

- [x] `append_padded_crop` が `Result<(), OronoError>` を返し、`crop.data.len() != crop.frames * KIBINAGO_FRAME_WIDTH * KIBINAGO_SHORT_SIDE` を検出して `OronoError::Inference`（期待値・実測値を含むメッセージ）にする
- [x] 縦・横の両パスで同じ検証を通る（片方だけ `extend_from_slice` のままにしない）
- [x] 既存テスト `bucket_padding_appends_white_along_each_orientations_long_axis` が引き続きパスする
- [x] 不整合 crop のテストが追加され、パニックではなく `Err` を表明する
- [x] 公開 API・`OronoConfig`・推論結果・テンソル形状に変更なし
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 合成 10 頁の CER が現行と一致（`examples/eval_bench`、参考値。この PBI では必須ではない）
- 実モデルを要する確認は PBI-25（バケット等価性）の `#[ignore]` テストに委譲する

### 統合テスト

- `RecordingBackend` 経由で「不整合 crop を含む頁」を認識し、`OronoError::Inference` が返りプロセスが生存することを確認

### 単体テスト

- `append_padded_crop` の長さ不整合（短い / 長い）テスト
- 正常系の縦横バイト一致テスト（既存を維持）
- `frames == 0` の扱い（`frame_bucket` 側の境界テストと整合すること）

## 実装アプローチ

- **Outside-In**: 不整合 crop でパニックする統合テストを Red で書き、`catch_unwind` で失敗を確認してから実装
- **Red-Green-Refactor**: 検証関数を1つ追加 → 両パスから呼ぶ → メッセージとエラー型を整える
- **リファクタリング**: 長さ計算の重複（`frames * FRAME_WIDTH * SHORT_SIDE`）を private helper に寄せる

## 見積もり

1 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし
- テスタビリティ: `RectifiedLine` のフィールドは `pub(crate)` のため `src/recognize/mod.rs` の `#[cfg(test)]` から任意の不整合を作れる
- 非機能要件: 正常系のホットパスに分岐を1つ増やすが、`data.len()` 比較のみで測定可能な影響はない

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# パニックし得るスライス添字を確認
grep -n "start..start + source_width\|extend_from_slice(&crop.data)" src/recognize/mod.rs
# 不変条件の生成元を確認（rectify が必ず frames*16*64 を返す）
grep -n "frames = (if vertical { ch } else { cw })" -A 6 src/recognize/rectify.rs
# 既存のパニックポリシーを確認
grep -n "parallel worker panicked" -r src/
```

確認済み（2026-12-13）: `src/recognize/mod.rs:51` に検証なしのスライス添字、`:40` に検証なしの `extend_from_slice`。`rectify_line` は必ず `frames * 16 * 64` を返すため現状は到達しないが、防御は無い。

### 実装手順

1. 不整合 crop を与えるテストを追加し、現行で panic（または未検出）になることを確認する。
2. `fn validate_crop_len(crop: &RectifiedLine) -> Result<(), OronoError>` を追加する。
3. `append_padded_crop` の冒頭で検証し、`Result` を返す形に変更。呼び出し元（`src/recognize/mod.rs:131`）で `?` する。
4. 縦横パスの長さ計算が helper と一致することをテストで固定する。

### 落とし穴

- `debug_assert!` だけにしない（release ビルドで消える）。
- 水平パスは `for row in 0..KIBINAGO_SHORT_SIDE` の途中で失敗し得るため、**部分的な `packed` を後段へ渡さない**こと。`Result` を返して呼び出し元で中断する。
- `target_frames = bucket_frames.max(crop.frames)` の `max` は現状常に `bucket_frames` になる（グループキーがバケットのため）。不整合検出でこの前提が崩れた場合はエラーにする。
- エラーメッセージに頁画像や文字列など個人データを含めない（形状・長さのみ）。

## 実装結果（2026-12-13）

- 本番コード: `src/recognize/mod.rs`
- `validate_crop_len` を追加し、`crop.data.len() == crop.frames * 16 * 64` を `append_padded_crop` の入口で検証するようにした。不一致は `OronoError::Inference`（期待値・実測値・フレーム数を含む）で返す。
- 縦横の両パスで検証を通し、検証は書き込み前に完了するため部分テンソルは `packed` に残らない。
- `bucket_frames < crop.frames` も不変条件破壊として `OronoError::Inference` にする（現状の呼び出し元はグループキー／Exact のため常に `bucket_frames >= crop.frames`）。
- 呼び出し元は `Result` を `?` で伝播し、バッチ詰め直し失敗時は推論を実行しない。
- 追加テスト: `inconsistent_crop_length_is_an_error_not_a_panic`（長さ不足・過剰 × 縦横、`packed` が空のままであることを表明）と `bucket_narrower_than_crop_is_rejected`（frames=40 / bucket=32）。
- 検証: `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test`。

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（統合/単体）
- [x] パニック発生箇所が新たに増えていないことをレビューで確認（PBI-27 の `expect` も汎用 `OronoError` へ修正済み）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
