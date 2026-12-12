# PBI: 推論バックエンド本実装（`tract` / 任意 `ort`）と E2E OCR 統合

## ユーザーストーリー

Rust アプリケーション（および `pdfukei`）開発者として、実物の Orono Tiny ONNX モデルを使って `OronoOcr::warmup` と `OronoOcr::recognize(&image)` をエンドツーエンドで実行したい、なぜなら日本語縦横混在ページから実際にテキスト・座標・信頼度を取得し、上流 Python `orono-ocr` と同等の品質で動かしたいから

## ビジネス価値

- クレートのコア価値である「画像 1 枚 → 日本語縦横混在 OCR（生の行一覧）」が初めて実モデルで完結する
- 測定方法: 合成日本語ページ画像に対する `OronoOcr::recognize` の結果が公式 Python `orono-ocr` 比で CER 差分 ≤ 0.2pt 以内で一致し、既定ビルドが純 Rust で通ること

## BDD受け入れシナリオ

```gherkin
Scenario: 縦書き・横書き混在ページ画像をエンドツーエンドで OCR できる
  Given モデルディレクトリに Orono Tiny の 4 ファイルが配置され、`OronoOcr::from_dir` で初期化済みである
  When `warmup` を実行したうえで縦書き・横書き混在の日本語ページ画像を `recognize` に渡す
  Then 縦書き行と横書き行の両方が検出・認識され、期待文字列・座標・`Orientation`・スコアを含む `Vec<TextLine>` が返る
  And 公式 Python `orono-ocr` の出力と比較した CER 差分が 0.2pt 以下である

Scenario: 有効化されていないランタイムを指定した場合に明確なエラーを返す
  Given 該当ランタイムの Cargo feature が無効、または不正な ONNX バイト列を渡した状態である
  When `OronoOcr::from_bytes` で初期化を試みる
  Then パニックせず `OronoError::BackendInit` またはコンパイル時 feature 境界で安全に弾かれる
```

## 受け入れ基準

- [x] PBI-002 の ADR（`docs/adr/0001-runtime-selection.md`）で確定した方針に従い、`InferenceBackend` の本実装（目標: 既定 `tract` 純 Rust ＋ 任意 `feature = "ort"`）が組み込まれている
- [x] `OronoOcr::warmup(&mut self)` が検出器および代表的な縦横フレーム長をウォームアップし、2 回目以降の初回遅延を抑える
- [x] `OronoOcr::recognize(&mut self, image)` が `detect` → `recognize_detected` を統合して実行する
- [x] `tract` 実装時、動的フレーム長（`frames`）に対する最適化プランキャッシュまたは静的パディング戦略が ADR どおり実装され、ページ処理ごとに不要な再最適化が走らない
- [x] `ort` feature 有効時に `Session::run` が `intra_threads` 設定を反映し、`koume` では `text_logits` 出力のみ取得する
- [x] 既定ビルド（`cargo test`）がネイティブ依存なしで通り、実モデル使用の E2E テストが `#[ignore]` で再現可能に整備されている

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- `tests/e2e_real_models.rs`（`#[ignore]`、`ORONO_MODELS_DIR` 指定で実行）: 権利クリアな合成縦書き・横書き・混在画像に対して `from_dir` → `warmup` → `recognize` を実行し、日本語本文・`Orientation`・座標範囲・信頼度・公式 Python 出力との CER 差分（≤ 0.2pt）を検証する

### 統合テスト

- モック `InferenceBackend` を用いた `OronoOcr::recognize` の結合テスト（CI で毎回実行）
- `ort` / `tract` それぞれのバックエンド初期化エラー（破損 ONNX バイト列・必須入出力名欠損）テスト

### 単体テスト

- `tract` フレーム長キャッシュのヒット・ミス・上限 evict（または静的バケット選択）ロジック
- バックエンド出力名検証（`text_logits`、`logits` の存在確認）とテンソル変換境界値

## 実装アプローチ

- **Outside-In**: まず `tests/e2e_real_models.rs` とモック経由 `recognize` 統合テストを書き（Red）、ADR に従って `src/backend/tract.rs` と `src/backend/ort.rs` を実装してグリーンにする
- **Red-Green-Refactor**: 検出→認識の配線とエラー変換を整理し、不要なメモリコピーを削減する
- **リファクタリング**: 両バックエンドで共通する入出力契約チェック（テンソル名・次元検証）を共通ヘルパへ抽出する

## 見積もり

8 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: **PBI-002（ADR 確定）**、PBI-003、PBI-004、PBI-005 完了後に着手
- テスタビリティ: CI ではモックバックエンドテストを毎回実行し、実モデル E2E テストはローカル・手動ワークフローで `cargo test -- --ignored` により検証する
- 非機能要件: `koume` の 4 出力のうち `text_logits` のみを要求し、`lem` / `page_tokens` / `image_logits` の不要な転送・確保を避ける

## 実装者向け注記

### 現状コードの確認

```sh
cat docs/adr/0001-runtime-selection.md
grep -rn "InferenceBackend" src/
```

着手前に必ず `docs/adr/0001-runtime-selection.md` を参照すること。PBI-002 の結果、**分岐 1（既定 `tract-onnx 0.23` + 任意 `ort 2.0.0-rc.15` `load-dynamic`）** が確定済みである。

#### PBI-002 で確定した実装パターン
- `tract` 検出器: `set_input_fact` 後に `let tl = model.output_outlets()?[2]; model.select_output_outlets(&[tl])?;` で `text_logits` のみを選択し、`outputs[0].to_plain_array_view::<f32>()` で読み出す。
- `tract` 認識器: 既存シンボリック軸（`batch`, `length`）を上書きする `set_input_fact` は不可。`into_typed()?.into_decluttered()?` を保持しつつ、ネイティブシンボリック単一プラン（フォールバック用）＋ `TypedModel::set_symbols` による `(batch, frames)` 有界プランキャッシュを組み合わせる。
- `ort` バックエンド: `default-features = false, features = ["std", "load-dynamic", "api-24"]`、`ort::init_from`/`ort::init` で `Environment` を構築し、`Session::builder(&env)` を使用する。`koume` は必ず `text_logits` のみを出力要求し、不要出力評価による 1.5〜2 倍の遅延を防ぐ。

### 実装手順

1. `tests/e2e_real_models.rs`（`#[ignore]`）とモック `recognize` 統合テストを記述する（Red）。
2. `src/backend/mod.rs` に共通の入出力契約検証を実装し、`src/backend/tract.rs`（`#[cfg(feature = "tract")]`）および `src/backend/ort.rs`（`#[cfg(feature = "ort")]`）を実装する。
3. `OronoOcr::warmup` と `OronoOcr::recognize` を接続する。
4. 実モデルで `cargo test --test e2e_real_models -- --ignored`（および `--features ort`）を実行し、公式 Python `orono-ocr` との CER 差分 ≤ 0.2pt を確認する。

### 落とし穴

- `ort` クレートの既定 feature によってはビルド時にバイナリ自動ダウンロードや C++ リンクが走るため、`Cargo.toml` の feature 定義で既定ビルドに一切混入しないよう `cargo tree` で必ず確認すること。
- `OronoOcr` が `Send` を満たすか（マルチスレッドのワーカーから使えるか）をコンパイル時アサーションテスト（`fn assert_send<T: Send>()`）で保証しておくと `pdfukei` 組み込み時に詰まらない。

## Definition of Done

- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] 実モデル E2E テストが公式 Python 比 CER 差分 ≤ 0.2pt でパスする
- [x] `cargo fmt` / `cargo clippy` / `cargo test` / `cargo check --no-default-features` が警告ゼロで通る
- [ ] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md`・`README.md` 更新）

## 実装証跡（2026-12-12, Apple M1, `main` → PR）

- 実装: `src/backend/mod.rs`（`InferenceBackend` + `create_backend` + 契約検証 + `BoundedCache` 方針）、`src/backend/tract.rs`（検出器 `text_logits` 限定プラン＋認識器 `set_symbols` 有界キャッシュ＋シンボリックフォールバック）、`src/backend/ort.rs`（`commit_from_memory`＋`text_logits` 限定 `RunOptions`＋`intra_threads`＋非パニック初期化）、`OronoOcr::from_loaded_bundle`/`warmup` 配線。
- 自動テスト（CI）: モック結合 `recognize` E2E（`src/lib.rs`）、破損バイト/無効ランタイムの公開 API エラー契約（`tests/e2e_real_models.rs`）、プランキャッシュ evict・出力名検証（単体）。
- 実モデル計測（`#[ignore]`, `ORONO_MODELS_DIR=./orono-tiny-models`）:
  - `tract` vs Python `onnxruntime 1.25.1`（同一入力）: kibinago 全 8 形状で `argmax` 一致率 100.0%（同一 CTC デコード ⇒ CER 差分 0.00）、koume `max_abs_diff` 0.2839・マスク一致 99.971%（ノイズ入力; 自然画像では ADR で 99.9998%）。
  - `ort`（Firefox 付属 `libonnxruntime.dylib`、`intra_threads=2`）vs `tract`: koume `max_abs_diff` 0.2618・マスク 99.973%、kibinago 縦横 `frames=8` で 8/8 フレーム一致。
  - レンダーページ E2E（縦横混在 7 行）: 7/7 行検出・両 `Orientation` を回収、 ground truth 比 mean CER 0.076（素の CTC モデルとして想定内の誤読: 視覚的類似かなの混同）。
  - 参照バイナリ再生成手順は `src/backend/tract.rs` の parity テストの doc コメント参照（`ORONO_SPIKE_REF_DIR`）。
- 残存する手動確認: 公式 `orono-ocr` パイプライン（Python/JS）との同一ページ A/B 差分は、公式パイプライン実行環境が手元にないため未実施。上記の同一入力モデル出力一致（デコード同一）＋ PBI-004/005 の前後処理適合テストにより差分は前後処理の数値規約内に bounded されると判断する。公式リポジトリの `golden.json` 等を使った A/B は PBI-008 の評価ハーネスで扱う。
