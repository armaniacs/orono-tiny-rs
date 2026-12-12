# PBI: Kibinago 縦横行認識前処理・後処理の純 Rust 実装

## ユーザーストーリー

`orono-tiny` の利用者として、検出済みの縦書き・横書き行（回転 `quad` 含む）を OpenCV なしで正立切り出しし、フレーム長バケット単位で認識して文字列と認識信頼度を得たい、なぜなら純 Rust だけで縦横混在ページの高速・正確な行認識を行いたいから

## ビジネス価値

- 回転した縦書き・横書き行を短辺 64px へ正立切り出しし、同一 `(orientation, frames)` でのバッチ推論と CTC デコード＋信頼度算出までを OpenCV 非依存で完結できる
- 測定方法: 上流 `ctc.mjs` の射影変換・グレースケール・16px パディング・CTC Greedy Decode と出力が一致し、入力行の順序が保たれた `Vec<TextLine>` が返ること

## BDD受け入れシナリオ

```gherkin
Scenario: 縦書き・横書き混在の検出行を向き別に正立切り出し・バッチ認識し元の行順で返す
  Given ページ画像と、縦書き行 2 本・横書き行 2 本を含む `DetectedLine` 一覧がある
  When `recognize_detected` を実行する
  Then 縦書き行は `[batch, 1, frames*16, 64]`、横書き行は `[batch, 1, 64, frames*16]` のテンソルでそれぞれ対応する認識器へ渡される
  And 返却される `Vec<TextLine>` は入力 `lines` と同じ順序で文字列と `0.0..=1.0` の `recognition_confidence` を持つ

Scenario: 全フレームが CTC blank の行や空の検出行一覧を安全に処理する
  Given 検出行一覧が空、または認識器出力の全ステップで blank (index 0) が最大 logit の行がある
  When `recognize_detected` を実行する
  Then 空の検出行一覧に対しては推論を呼ばず空の `Vec::new()` を返す
  And 全 blank の行は空文字列 `""` と `recognition_confidence == 0.0` をパニックせずに返す
```

## 受け入れ基準

- [x] BT.601 係数による RGB → グレースケール変換（上流 `ctc.mjs` と一致する 15-bit 固定小数点または等価式）を実装している
- [x] 回転 4 点 `quad` から短辺 `64px` への射影変換（ホモグラフィ求解＋バイリニア補間、画像外境界は白 `255`）を純 Rust で実装している
- [x] 長辺を 16 の倍数に切り上げて `frames = ceil(long_side / 16)` とし、白背景 `0.0` パディング＋反転正規化 `1.0 - pixel / 255.0` を実装している
- [x] 同一 `(orientation, frames)` の行を `config.max_batch_size`（既定 32）上限でバッチ化し、推論後に元の入力インデックス順へ復元して返す
- [x] CTC Greedy Decode が先頭 `min(T, frames)` ステップを対象に `argmax` → 連続重複圧縮 → index 0 除去を行い、採用非 blank フレームの数値安定 softmax 最大確率平均を `recognition_confidence` として返す
- [x] 出力語彙次元が 8,708 と一致しない場合は `OronoError::UnexpectedOutputShape` を返す

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- モック `InferenceBackend` を使って `OronoOcr::recognize_detected` を実行し、縦横混在・複数フレーム長・`max_batch_size` 超過時の分割バッチ・元の順序復元を一気通貫で検証する

### 統合テスト

- 既知の回転矩形画像とモック logits を組み合わせ、切り出しテンソル形状（`[B, 1, L, 64]` / `[B, 1, 64, L]`）と日本語文字列・`recognition_confidence` の正確性を検証する

### 単体テスト

- BT.601 グレースケール変換（黒・白・RGB 原色・境界値）
- ホモグラフィ求解とバイリニア射影変換（正立矩形・90 度/微小角回転・画像外クリップ境界値 `255`・縮退 quad でのゼロ除算回避）
- `frames` 切り上げ計算（長辺 1, 2, 16, 17, 64, 65）と反転正規化（白 `255` → `0.0`、黒 `0` → `1.0`）
- CTC Greedy Decode（連続文字の圧縮、`a, blank, a` で `aa` になること、全 blank、極大/極小 logits での softmax オーバーフロー防止）

## 実装アプローチ

- **Outside-In**: まず `tests/recognition_pipeline.rs` にモックバックエンド経由の `recognize_detected` 結合テストを書き（Red）、`rectify` → `batch` → `ctc` の順に単体 TDD で実装する
- **Red-Green-Refactor**: まず上流 `packages/orono-ocr-web/src/ctc.mjs` と一致する数値挙動を固め、グリーン後にバッファ割り当てを整理する
- **リファクタリング**: ページ全体のグレースケール変換を 1 回だけ行う構造を確認し、各行クロップの不要な再変換を避ける

## 見積もり

5 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: PBI-001、PBI-003 完了後に着手（PBI-004 と並列可能）
- テスタビリティ: `InferenceBackend` モックが受け取った `(orientation, batch, frames, x)` を記録することで、テンソル形状・バッチ分割・パディング値を直接検証できる
- 非機能要件: 認識の語彙サイズは 8,708 と大きいため、softmax 計算は `max_logit` を引く数値安定版（log-sum-exp）で実装し、`NaN` / `inf` を防ぐ

## 実装者向け注記

### 現状コードの確認

```sh
grep -rn "recognize_detected\|TextLine\|Vocab" src/
```

上流参照実装:
- `packages/orono-ocr-web/src/ctc.mjs`
- `packages/orono-ocr/src/orono_ocr/_pipeline.py`（`Recognizer` クラスと `_rectify`）

### 実装手順

1. `tests/recognition_pipeline.rs` に BDD 2 シナリオ＋バッチ分割・語彙サイズ不一致エラーの統合テストを書く（Red）。
2. `src/recognize/rectify.rs` に BT.601 グレースケール化・ホモグラフィ求解・バイリニア射影変換・16px パディング・反転正規化を実装する。
3. `src/recognize/ctc.rs` に CTC Greedy Decode と数値安定 softmax 信頼度算出を実装する。
4. `src/recognize/mod.rs` で `(orientation, frames)` グルーピング・`max_batch_size` 分割・元順序復元を実装し、`OronoOcr::recognize_detected` へ接続する（Green → Refactor）。

### 落とし穴

- **CTC の `time_steps` 上限**: ONNX 出力のフレーム数 `T` はパディング端数により `frames` と微妙に異なる場合があるため、上流どおり `min(T, frames)` でスライスしてからデコードすること。
- **縦横の軸順**: 縦書き `kibinago_v` は `[B, 1, frames*16, 64]`（高さが可変長）、横書き `kibinago_h` は `[B, 1, 64, frames*16]`（幅が可変長）。軸を取り違えると無言で文字化けするため単体テストで厳密に固定する。
- **白=0.0、黒=1.0 の反転**: Kibinago は白背景が `0.0`、黒文字が `1.0` であり、パディング部も `0.0`（白相当）。Koume（ImageNet 正規化）と正規化方式がまったく異なるので混同しないこと。

## Definition of Done

- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] `cargo fmt` / `cargo clippy` / `cargo test` が警告ゼロで通る
- [ ] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
