# PBI: Phase 0 スパイク — INT8 ONNX 演算子検査と推論ランタイム選定

## ユーザーストーリー

`orono-tiny` 開発者として、実物の Orono Tiny INT8 ONNX モデル 3 つを `tract-onnx` と `ort` で実際に読み込み・推論して比較したい、なぜなら未対応の量子化演算子や実用外の速度劣化を本実装前に発見し、既定ランタイムの採用・分岐判断を根拠つきで確定したいから

## ビジネス価値

- 最大の技術リスク（`tract-onnx` の INT8 量子化演算子対応と動的フレーム長性能）を最小コストで早期に解消できる
- 測定方法: 3 モデルの演算子一覧、ロード・推論結果、Python `onnxruntime` 比の数値誤差・CER 差分、CPU 1 頁レイテンシを記録した ADR（`docs/adr/0001-runtime-selection.md`）が確定していること

## BDD受け入れシナリオ

```gherkin
Scenario: 3 つの INT8 ONNX モデルの演算子と入出力契約を検査しランタイム挙動を記録する
  Given ローカル一時ディレクトリに `koume_int8_light.onnx`、`kibinago_v_int8.onnx`、`kibinago_h_int8.onnx`、`vocab.json` が配置されている
  When スパイク検査コマンドを実行して各モデルの opset・演算子種別・`tract-onnx` および `ort` でのロード結果を収集する
  Then 3 モデルすべての演算子一覧と入出力テンソル仕様がレポート出力される
  And 合格基準に照らしたランタイム採用判断が `docs/adr/0001-runtime-selection.md` に記録される

Scenario: `tract-onnx` で未対応演算子や制約に遭遇した場合に原因を特定してフォールバック案を提示する
  Given `tract-onnx` でモデル最適化または推論が失敗する条件がある
  When スパイク実行で失敗したノード名・演算子種別・入力形状を記録する
  Then どのモデルのどの演算子が原因かが明示される
  And 設計書セクション 3.2 の分岐（`ort` feature 委譲、または FP32 経路再評価）の判断材料が揃う
```

## 受け入れ基準

- [x] 3 つの INT8 ONNX それぞれの opset バージョン、全 `op_type` 出現回数、動的軸が一次実測で一覧化されている
- [x] `tract-onnx` でのロード・`into_optimized`・`into_runnable`・ダミー推論（`kibinago` は複数 `frames` 長 `4, 8, 16, 32`）の成否・最適化時間・メモリ使用量が記録されている
- [x] 合成日本語テスト画像（縦・横・混在）を用いて、公式 Python `orono-ocr`（`onnxruntime`）と `tract` / `ort` の `text_logits` 最大絶対誤差・`logits` argmax 一致率・CPU レイテンシが計測されている
- [x] `docs/adr/0001-runtime-selection.md` に計測データと採用ランタイム（および不合格時の分岐決定）が記録されている
- [x] 設計書（`docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md`）の「不明」だった INT8 演算子項目が実測結果で更新されている
- [x] スパイク用モデルファイルや実スキャン画像がリポジトリにコミットされていない

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- スパイク用 example（`examples/runtime_spike.rs`、`#[ignore]` 付き統合テストまたは手動実行 CLI）で、3 モデルを順に読み込み検証サマリを JSON / Markdown で出力できることを検証する

### 統合テスト

- ONNX 存在時のみ走る `#[ignore]` テストで、`koume`（`[1, 3, 1024, 1024]` + `valid`）と `kibinago_v`/`kibinago_h`（`frames = 8`）の推論出力形状が `onnx-io-contract.json` と一致することを検証する

### 単体テスト

- 出力テンソル形状検証ロジック（`frames_out = floor(floor(floor(floor(length/2 - 1/2)/2)/2)/2) + 1`、`vocab == 8708`）
- 数値誤差・argmax 一致率計算ヘルパの境界値テスト

## 実装アプローチ

- **Outside-In**: まずスパイクの検証項目・出力形式・合格基準チェック（`max_abs_diff`・`argmax_match_rate`・`cer_diff`）をテスト付きで定義し、最小限のロード・推論コードで実モデルへ接続する
- **Red-Green-Refactor**: 本番コードへ混ぜず `examples/` と ADR に隔離し、スパイク完了後に不要な試作コードは整理する
- **リファクタリング**: 確定した `tract` / `ort` の呼び出しパターンを PBI-006 の実装者向け注記へ反映する

## 見積もり

5 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: PBI-001 完了後に着手
- テスタビリティ: モデル未配置の CI 環境でも通常の `cargo test` が落ちないよう、実モデル依存テストは `#[ignore]` とし、環境変数 `ORONO_MODELS_DIR` でパスを受け取る
- 非機能要件: `tract-onnx` の `kibinago` 動的長実行で毎回 `into_optimized` が走ると致命的に遅くなる可能性があるため、シンボリック軸の可否とバケットキャッシュ戦略を必ず実測する

## 実装者向け注記

### 現状コードの確認

```sh
grep -rn "InferenceBackend\|RuntimeKind" src/
ls -la docs/superpowers/specs/
```

### 実装手順

1. リポジトリ外または `.gitignore` 対象の `./orono-tiny-models/` へ HF から 4 ファイルを取得する（コミット禁止）。
2. Python（`onnx` パッケージ）で 3 つの `.onnx` の opset と `op_type` カウントをダンプする。
3. 出力検証ヘルパの単体テストを先に書き（Red）、`examples/runtime_spike.rs` を実装して `tract-onnx` と `ort`（feature ゲート）で 3 モデルを実行する。
4. 合成日本語ページ画像（権利クリア）を使い、公式 Python `orono-ocr` と出力テンソル・CTC 結果・CPU 処理時間を比較する。
5. 結果を `docs/adr/0001-runtime-selection.md` に記録し、設計書の「不明」項目と `pbi/2026-12-12-06-feat-runtime-backends-and-e2e-ocr.md` の前提を更新する。

### 落とし穴

- `koume_int8_light.onnx` は入力に `bool` 型テンソル `valid [1, 1024, 1024]` を要求する。`tract` / `ort` それぞれで `bool` テンソルの受け渡し型に注意する。
- `koume` は 4 つの出力（`lem`, `page_tokens`, `text_logits`, `image_logits`）を持つ。`text_logits` のみを出力指定した場合に不要なノードが刈り込まれて高速化されるかも確認すると有益。
- `ort` クレートはバージョンにより `download-binaries` / `load-dynamic` 等の feature 挙動が異なるため、純 Rust 既定ビルドへ影響しないよう `optional = true` を徹底する。

## Definition of Done

- [x] 全 BDD シナリオが検証され、スパイク再現手順が文書化されている
- [x] テストカバレッジが基準を満たす（単体＋`#[ignore]` 実モデル統合テスト）
- [x] `docs/adr/0001-runtime-selection.md` が作成・レビュー済み
- [x] 設計書の未確認事項（INT8 演算子）が実測値で更新済み
- [x] モデルバイナリが git 管理外であることを `git status` で確認済み
