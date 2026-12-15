# PBI: tract/ort 間で重複するモデル入出力契約を 1 箇所に集約する

## ユーザーストーリー
メンテナとして、モデルの入出力名・テンソル形状・入力長検証を 1 箇所で管理したい。現在 `tract` と `ort` のバックエンドに同じ定数・検証・形状選択がコピーされており、モデル契約やエラー文言を変えるたびに両方を更新し、片方だけ漏れる恐れがあるからだ。

## ビジネス価値
- モデル契約の変更コストを下げ、ランタイム間で検証内容やエラー文言がずれる退行を防ぐ。
- 新しいバックエンドやモデル更新を追加する際、入出力契約の知識を再入力せず実行部分だけに集中できる。
- 公開 API・既存の推論結果・既存のエラー文言は変えない。

## 優先度
- 順位: 3 / 10
- RICEスコア: 0.80（Reach=3 / Impact=1 / Confidence=80% / Effort=3 SP）
- 根拠: バックエンド 2 系統と将来の追加実装に横断的に効く契約整理。外部挙動は変えずにテストで固定できる範囲が広く、着手可能。

## BDD受け入れシナリオ

```gherkin
Scenario: 契約違反の検出が全バックエンドで共通になる
  Given モデル入出力契約の共通検証関数がある
  When 長さや形状が契約と異なる検出器入力・認識器入力を検証する
  Then tract と ort のどちらの実行経路でも同じ種別・文言の OronoError が返る

Scenario: 正常なモデル実行の入出力処理が共通関数を通る
  Given 有効なモデルと正しい形状の入力テンソルがある
  When tract または ort バックエンドで検出・認識を実行する
  Then 入力長検証・形状決定・出力形状検証・フラット化は共通関数を通り、従来と同じ出力が得られる
```

## 受け入れ基準
- [x] `DETECTOR_INPUT_X` / `DETECTOR_INPUT_VALID` / `DETECTOR_OUTPUT` / `DETECTOR_OUTPUTS` / `RECOGNIZER_INPUT` / `RECOGNIZER_OUTPUT` を `src/backend/mod.rs`（または新しい契約モジュール）に一度だけ定義する
- [x] 検出器入力長検証、検出器ロジットの形状検証・フラット化、認識器 `shape4` の決定、認識器ロジットの形状検証・フラット化を共有関数化し、`tract.rs` / `ort.rs` の重複定義・重複メッセージを削除する
- [x] tract 固有の `to_plain_array_view` と C-order 契約チェック（`plain_view_slice`）は tract 側に残し、共通の抽出関数は形状・スライスを受け取る形にする
- [x] ort の次元変換（`i64` → `usize`）は ort 側で行い、共有検証関数は `&[usize]` を受ける
- [x] エラー種別・文言、正常時の出力、公開 API は従来と変わらない
- [x] `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` / `cargo check --features ort` / `cargo check --no-default-features` が通る

## テスト戦略（t_wadaスタイル）

### 単体テスト（CI・バックエンド不要）
- 共有の入力長検証関数に、境界ちょうどの長さ・1 バイト不足・過剰・計算オーバーフローを与え、従来と同じ `OronoError::Inference` 文言になることを表駆動で確認する。
- 共有の認識器 `shape4` 関数が縦・横で `[batch, 1, length, 64]` / `[batch, 1, 64, length]` を返すことを確認する。
- 共有の出力形状検証・フラット化関数に、契約どおりの形状、別チャネル数、別ステップ数、値数不一致を与え、従来の結果・エラーを確認する。

### バックエンド契約テスト
- `src/backend/mod.rs` の既存テスト（`validate_*` 系、`require_output_names`）を維持し、共通関数経由でも同じ振る舞いをすることを確認する。
- tract の実モデルを使う既存の `#[ignore]` テストと `src/lib.rs` のモック E2E テストで、検出・認識の出力が変わらないことを確認する。
- `ort` feature は `cargo check --features ort` でコンパイルと警告ゼロを確認する（実行テストは `ORT_DYLIB_PATH` がある環境のみ）。

## 実装アプローチ
- **Red**: 共有の抽出・形状決定関数に対する単体テストを先に追加する（未実装の関数を呼ぶテストはコンパイル失敗、既存の検証結果と突き合わせる）。
- **Green**: 定数と検証・抽出関数を `backend/mod.rs` 側へ移し、`tract.rs` と `ort.rs` を共有関数呼び出しに置き換える。
- **Refactor**: 重複していたローカル定数・重複エラーメッセージ・未使用 import を削除し、feature 無効時の dead_code 警告を整える。

## 見積もり
3 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。
- `#[cfg(feature = "tract")]` / `#[cfg(feature = "ort")]` の差を跨ぐため、共通部分は `#[cfg(any(feature = "tract", feature = "ort"))]` で必要な範囲だけをコンパイルする。
- 公開 API は変更しない（`backend` は crate 非公開）。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "DETECTOR_OUTPUTS\|RECOGNIZER_OUTPUT\|DETECTOR_INPUT" src/backend/tract.rs src/backend/ort.rs
grep -n "unexpected koume input length\|unexpected recognizer input\|validate_koume_text_logits_shape\|validate_kibinago_logits_shape" src/backend/tract.rs src/backend/ort.rs src/backend/mod.rs
```

確認済み（2026-12-15）: 以下は未実装で、重複が存在する。
- 定数: `src/backend/tract.rs:33-38` と `src/backend/ort.rs:22-31` に `DETECTOR_OUTPUT` / `DETECTOR_OUTPUTS` / `RECOGNIZER_OUTPUT` などが別定義。
- 検出器入力長検証: `src/backend/tract.rs:425-440` と `src/backend/ort.rs:125-140` に同一メッセージのチェックが重複。
- 認識器 `shape4`: `src/backend/tract.rs:653-657` と `src/backend/ort.rs:169-173` に同じ条件分岐が重複。
- 出力検証・フラット化: `src/backend/tract.rs:449-453` / `src/backend/tract.rs:905-916` と `src/backend/ort.rs:152-157` / `src/backend/ort.rs:183-188` に平行実装がある。
- 共有済みの検証関数: `src/backend/mod.rs:45-142`（`validate_koume_text_logits_shape`, `validate_kibinago_logits_shape`, `validate_recognizer_input`）。

### 実装手順
1. `src/backend/mod.rs` に共有関数（例: `detector_tensor_output`, `extract_detector_logits`, `recognizer_shape4`, `extract_recognizer_logits`）と共有定数を追加する。
2. 共有関数の単体テストを追加し、旧実装と同じ `OronoError` 文言・値を確認する。
3. `src/backend/tract.rs` の重複定数・チェック・形状分岐を共有関数に置き換える（`plain_view_slice` は tract 側に残す）。
4. `src/backend/ort.rs` の重複定数・チェック・形状分岐を共有関数に置き換える（`shape.iter().map(|&d| d as usize)` のような型変換で共有関数へ渡す）。
5. `cargo clippy --all-targets -- -D warnings`、`cargo check --no-default-features`、`cargo check --features ort` を実行する。

### 落とし穴
- 既存テストがエラーメッセージの部分文字列を検証している場合がある（例: `koume inference failed`, `unexpected koume input length`）。共有化の際に文言を変えない。
- `validate_koume_text_logits_shape` は `OronoError::Inference` を返すが、認識器の一部エラーは `UnexpectedOutputShape` を返す。既存の種別を混ぜない。
- `ort` feature だけ有効・`tract` feature だけ有効・両方有効・どちらも無効の 4 パターンで dead_code 警告や未使用 import が出ないようにする。
- `plain_view_slice` は tract 専用の C-order 契約チェック。共通化して ort の `try_extract_tensor` と混ぜない。

## Definition of Done
- [x] 全 BDD シナリオが自動テスト・既存テストで固定されパスする
- [x] 重複していた定数・検証・形状選択が共有実装に統合されている
- [x] 必須チェックと `cargo check --features ort` が通る
- [ ] コードレビュー完了
- [x] ドキュメント（rustdoc・CHANGELOG の必要な記載）更新済み
