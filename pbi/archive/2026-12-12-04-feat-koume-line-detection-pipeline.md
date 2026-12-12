# PBI: Koume 行検出前処理・後処理の純 Rust 実装

## ユーザーストーリー

`orono-tiny` の利用者として、OpenCV なしで任意のサイズのページ画像から Koume 用の入力テンソル生成と検出結果（回転 4 点 `quad`・輪郭 `polygon`・書字方向・検出スコア）の抽出を行いたい、なぜなら純 Rust 既定ビルドを保ちながら上流 `orono-ocr` と一致する高精度な縦横行検出を実現したいから

## ビジネス価値

- OpenCV ネイティブ依存を完全に排除し、単一バイナリ配布しやすい純 Rust 検出パイプラインを実現できる
- 測定方法: 上流 `orono-ocr-web` のゴールデンフィクスチャ（Letterbox / PSE / 輪郭 / 回転矩形）と許容誤差内で一致し、縦・横・回転行の書字方向が正しく判定されること

## BDD受け入れシナリオ

```gherkin
Scenario: 縦書き・横書き混在ページから検出入力を生成し行の座標と書字方向を復元する
  Given 任意の解像度の RGB ページ画像と、その画像に対する Koume の `text_logits` 出力がある
  When 純 Rust の検出前処理（Letterbox + ImageNet 正規化 + `valid` マスク）および後処理（PSE + 輪郭 + 回転 4 点 quad 復元）を実行する
  Then 縦長領域は `Orientation::Vertical`、横長領域は `Orientation::Horizontal` として返される
  And 各行の `quad` と `polygon` が元画像座標系 `[0, width-1] x [0, height-1]` に収まる

Scenario: スコア不足や極小ノイズ領域・空ページを安全に除外する
  Given 平均確率スコアが閾値 0.85 未満の領域、または面積が `min_area`（8px）未満のノイズのみを含む `text_logits` がある
  When 検出後処理を実行する
  Then パニックせず空の行一覧 `Vec::new()` が返る
```

## 受け入れ基準

- [x] Letterbox 前処理が `scale = 1024 / max(h, w)`、偶数丸め（half-to-even）、エリア平均縮小、左上白（255）パディング後 ImageNet 正規化（NCHW `[1, 3, 1024, 1024]`）、分離最近傍 `valid` マスク（`[1, 1024, 1024]` bool）を上流 `letterbox.mjs` / `_pipeline.py` と一致する仕様で実装している
- [x] PSE（Progressive Scale Expansion）が `logit > 0 && valid` の 2 値化、`core &= full`、4 近傍連結成分（`min_area = 8`）、上下左右順 FIFO BFS 拡張、平均確率スコア `>= 0.85` フィルタを実装している
- [x] 輪郭抽出・`approxPolyDP`（`0.002 * arcLength`）・凸包＋回転キャリパー法による最小外接回転矩形（`minAreaRect`）で `+x` 最接近辺から時計回りの 4 点 `quad` と元画像座標系の `polygon` を返す
- [x] 書字方向判定が上流と同一基準（`norm(q3 - q0) < norm(q1 - q0)` で `Horizontal`、それ以外で `Vertical`）である
- [x] 1x1 画像・極端なアスペクト比（例: 4000x50）・全背景画像・傾いた矩形でパニックや NaN が発生しない

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- モック `InferenceBackend` が既知の合成 `text_logits` を返す状態で `OronoOcr::detect(&image)` を呼び、縦行・横行・回転行の `DetectedLine` が期待座標・書字方向・スコアで返ることを検証する

### 統合テスト

- 上流 `packages/orono-ocr-web/test/fixtures/` のアルゴリズム契約（Letterbox 出力値、PSE ラベル展開、回転矩形頂点順序）と同等のテストフィクスチャで一気通貫パリティを検証する

### 単体テスト

- `round_half_to_even` と `letterbox_geometry`（縦長・横長・正方形・1024 未満拡大・1024 超縮小）
- ImageNet 正規化値（白パディング画素が `(1.0 - mean) / std` になること）と `valid` マスク境界
- PSE 連結成分と 2 成分競合時の FIFO タイブレーク順序（上→下→左→右）
- 輪郭トレース・`approxPolyDP`・最小外接回転矩形の頂点順序と縮退ケース（面積 0・共線点）
- 書字方向判定と逆レターボックス座標クリップ

## 実装アプローチ

- **Outside-In**: まず `OronoOcr::detect` に対する縦横混在・空ページの結合テストを書き（Red）、`letterbox` → `pse` → `contour` → `rotated_quad` の各純 Rust モジュールを単体 TDD で構築する
- **Red-Green-Refactor**: まず上流 `packages/orono-ocr-web/src/*.mjs` の数値規約を忠実に再現し、全テスト緑の後に不要なアロケーション削減等の最適化を行う
- **リファクタリング**: バッファ再利用やイテレータ整理を行い、`1024x1024` 処理の無駄なコピーを削る

## 見積もり

8 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: PBI-001 完了後に着手（PBI-002・003 と並列可能）
- テスタビリティ: `InferenceBackend` をモック化することで、実 ONNX モデルなしで前処理・後処理の全分岐を決定論的にテストできる
- 非機能要件: `1024x1024` マップ上の PSE BFS・輪郭抽出はページあたりの処理時間に直結するため、ヒープ確保を抑えたフラット配列（`Vec<i32>` / `Vec<u8>`）ベースで実装する

## 実装者向け注記

### 現状コードの確認

```sh
grep -rn "detect\|DetectedLine" src/
```

上流参照実装（`https://github.com/Mori-kamiyama/orono-ocr`）の以下のファイルを仕様参照元とする。

- `packages/orono-ocr-web/src/letterbox.mjs`
- `packages/orono-ocr-web/src/pse.mjs`
- `packages/orono-ocr-web/src/contour.mjs`
- `packages/orono-ocr-web/src/rotated_quad.mjs`
- `packages/orono-ocr/src/orono_ocr/_pipeline.py`

### 実装手順

1. `tests/detection_pipeline.rs` にモックバックエンド経由の `detect` テスト（縦横混在・傾き行・スコア未満/極小領域除外）を書く（Red）。
2. `src/detect/letterbox.rs` を実装（偶数丸め、エリア縮小、白パディング後 ImageNet 正規化、`valid` マスク、逆変換行列）。
3. `src/detect/pse.rs` を実装（2 値化、4 近傍ラベリング、FIFO BFS 拡張、平均確率スコア算出）。
4. `src/detect/contour.rs` と `src/detect/rotated_quad.rs` を実装（外輪郭トレース、`approxPolyDP`、凸包、回転キャリパー法、頂点整列、書字方向判定、逆写像＋クリップ）。
5. `OronoOcr::detect` へ統合し全テストをグリーンにする。

### 落とし穴

- パディング色（白 255）は **ImageNet 正規化の前** に塗る必要がある（正規化後に 0.0 で埋めると上流と異なる値になる）。
- Rust 標準の `f64::round()` は half-away-from-zero であり、Python の `round()`（`round_ties_even`）と端数 `.5` で 1px ずれる。Rust 1.77+ の `f64::round_ties_even()` / `f32::round_ties_even()` を明示的に使うこと。
- 上流 Python/JS は `quad` のみ元画像座標へ逆変換しているが、本クレートは `polygon` も元画像座標へ逆変換して `DetectedLine.polygon` に格納する（`pdfukei` の `OcrRawLine.polygon` と座標系を一致させるため）。
- OpenCV 4.11 数値規約を参考にした場合は `NOTICE` の帰属表示を維持すること。

## Definition of Done

- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] `cargo fmt` / `cargo clippy` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
