# PBI: 推論ロジットの `to_vec` コピーを廃止して所有権を移譲する

## ユーザーストーリー
メモリとレイテンシに敏感な環境で OCR を動かす利用者として、認識・検出バックエンドが返したロジットを丸ごと複製せずにデコードしてほしい。現在 `extract_recognizer_logits` / `extract_detector_logits` は `data.to_vec()` で全ロジットを複製しており、バッチ次第で 100 MB 超の余分な確保とコピーが発生するからだ。

## ビジネス価値
- tract バックエンドで最大級の一時コピー（検出器 8 MB、認識器はバッチサイズ×ステップ×8,708×4 B）をなくし、ピーク RSS と推論後処理時間を削減する。
- 形状・データ長検証の単一情報源（`validate_*` と抽出関数）を維持したまま、所有権ベースの内部契約へ移行する。
- 出力・公開 API・エラー文言は変更しない。

## 優先度
- 順位: 4 / 12
- RICEスコア: 1.87（Reach=4 / Impact=2 / Confidence=0.7 / Effort=3 SP）
- 根拠: 全推論呼び出しのピークメモリに効くが、内部 trait と各 backend の戻り値型を変えるため中規模。tract の所有権取得 API を実装時に確認する必要がある。

## BDD受け入れシナリオ

```gherkin
Scenario: tract バックエンドの認識ロジットが追加コピーなしでデコードされる
  Given tract バックエンドが [batch, steps, 8708] のロジットを返す
  When recognize_detected が認識結果をデコードする
  Then デコード結果と信頼度は従来と一致し、フルサイズの二重バッファを持たない

Scenario: 検出器ロジットの形状不正は従来どおりエラーになる
  Given 検出器出力が [1, 2, 1024, 1024] でない、またはデータ長が一致しない
  When 出力を抽出する
  Then 従来と同じ趣旨の OronoError が返る

Scenario: ort バックエンドでも同じ抽出契約を満たす
  Given ort バックエンドの出力が所定形状である
  When logits を返す
  Then 契約検証・値・エラーは tract と同一で、コピーは 1 回以内に収まる
```

## 受け入れ基準
- [x] backend 内部境界の戻り値を、所有ロジットバッファを持つ型（例: `RecognizerOutput { steps, logits: LogitsBuffer }` / `DetectorLogits`）へ変更する
- [x] tract の検出器・認識器は `TValue` を消費して所有バッファを取り出し、`data.to_vec()` によるフルコピーを行わない
- [x] ort は既存出力の借用 API に合わせて 1 回のコピーに留め、値と検証を維持する
- [x] `validate_koume_text_logits_shape` / `validate_kibinago_logits_shape` / C-order 契約（`plain_view_slice`）の検証は維持する
- [x] `src/recognize/mod.rs` のデコード・行文脈エラー・CTC 等価性の結果とエラー文言が変わらない
- [x] バッチ計画のメモリ予算式は**当面変更しない**（`to_vec` 分の 2 倍計上を保守的余裕として残し、バッチ分割と出力を不変にする）。コメントと `max_batch_size_doc_matches_internal_constants` テストの文言を実態に合わせる
- [x] 実モデルでのピーク RSS と処理時間を計測し、`docs/eval/` に記録する

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- モック backend の `recognize` / `recognize_detected` 統合テストで、非有限 logits・形状不正・正常デコードが従来どおり動くことを確認する。
- 実モデル e2e（`#[ignore]`）でテキスト・信頼度が不変であることを確認する。

### 統合テスト
- `tests/runtime_spike.rs`、`tests/e2e_real_models.rs` など既存の backend 契約テストを新戻り値型へ移行し、tract / ort で同じ形状・長さ検証結果になることを確認する。

### 単体テスト
- 抽出関数の形状・データ長検証テスト（`src/backend/mod.rs:776-845` 付近）を新型に対して更新する。
- tract の `decode_logits` が所有バッファを返すこと、検出器で同じ抽出関数を使うことをテストする。
- モック `InferenceBackend` 実装（`src/lib.rs`、`src/recognize/mod.rs`、`src/pages.rs` のテスト群）を新シグネチャへ更新する。

## 実装アプローチ
- **Red**: 新しい所有ロジット型と抽出契約のテストを先に追加する（既存テストがコンパイルできるよう最小の型だけ先に導入する）。
- **Green**: tract の `run_detector` / `decode_logits` を所有抽出へ変更し、ort と mocks を追随させる。
- **Refactor**: `extract_*` の検証ロジックと所有変換を整理し、不要な `to_vec` を削除する。ドキュメントコメントを更新する。

## 見積もり
3 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし（内部 trait 変更のみ）。
- tract 0.23.11 の所有権取得 API（`TValue::into_tensor` / plain array の所有変換など）は実装時に実際の型で確認する。借用ビューしか得られない場合は、`TValue` 自体を保持する設計を検討し、コピー回数を増やさない。
- `ort` の `try_extract_tensor::<f32>()` は出力への借用を返すため、`outputs` の生存中にコピーする現行 1 回を維持する。
- `request_retained_bytes` は `logits × 2` を予算に数えている。式を変えると巨大ページのバッチ分割が変わり、出力が変わり得るため、この PBI では予算式を維持し、別 PBI で計測後に再検討する。
- `src/backend/mod.rs` の抽出関数は `#[cfg(any(feature = "tract", feature = "ort"))]`。`--no-default-features` でもビルドが通るよう cfg を維持する。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "to_vec()" src/backend/mod.rs src/backend/tract.rs src/backend/ort.rs
grep -n "fn extract_\|fn decode_logits\|type.*Vec<f32>" src/backend/mod.rs src/backend/tract.rs
```

確認済み（2026-12-17）: 未実装。
- `src/backend/mod.rs:202-215` の `extract_detector_logits` が `Ok(data.to_vec())` を返す。
- `src/backend/mod.rs:220-238` の `extract_recognizer_logits` が `Ok((steps, data.to_vec()))` を返す。
- `src/backend/tract.rs:430-438`（検出器）と `:888-898`（`decode_logits`）が `to_plain_array_view::<f32>()` のスライスを渡している。
- `src/backend/ort.rs:134` / `:161` も同じ抽出関数を呼ぶ。
- `InferenceBackend::run_detector` / `run_recognizer` は `src/backend/mod.rs:327-388` で `Vec<f32>` / `(usize, Vec<f32>)` を返す。
- `src/config.rs` の `max_batch_size` doc は `to_vec` コピー分を 2 回計上する旨を記載している（`src/config.rs:34-39`）。

### 実装手順
1. 所有ロジット型（例: `pub(crate) struct Logits { data: Vec<f32> }`、必要なら検出器用の別名）を定義し、既存の形状・長さ検証を保つ抽出関数のテストを先に更新する。
2. tract の `decode_logits` / `run_detector` を、借用ビューではなく所有データを返す経路へ変える。検証は抽出時に一括で行う。
3. ort の 2 箇所を新抽出関数へ適合させ、`run_detector` / `run_recognizer` の内部 trait とモック実装を更新する。
4. 予算式と `config.rs` の doc / テスト文言を整合させ、計測と全チェックを実行する。

### 落とし穴
- 検証（形状・長さ）を忘れて所有変換だけを行うと、不正出力がデコードで panic し得る。検証→所有変換の順を守る。
- `plain_view_slice` の非 C-order エラーは既存テストで固定されている。新経路でも維持するか、明示的に同等のエラーを返す。
- tract のワーカー並列（`map_ordered`）では `RecognizerBatch` が所有 input を持つ前提。戻り値が所有型でも `Send` 要件を満たすことを確認する。
- `request_retained_bytes` の `×2` をこの PBI で外さない。外すと予算境界テストや実モデルのバッチ分割が変わる可能性がある。
- `src/recognize/mod.rs` の `decode_batch_output` は `output: Result<(usize, Vec<f32>), OronoError>` を直接受け取るため、新型へ合わせる際にスライス長の検証箇所を二重化しない。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] tract の本番経路からフルサイズの `to_vec()` コピーが消えている
- [x] 既存テスト・必須チェック（feature 組み合わせ含む）が通る
- [x] 実モデル計測結果が `docs/eval/` に記録されている
- [x] コードレビュー完了
- [x] ドキュメント（コメント / CHANGELOG）更新済み
