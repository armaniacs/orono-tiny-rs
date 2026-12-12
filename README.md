# orono-tiny-rs

日本語の縦書き・横書き混在文書向け軽量 OCR モデル群「[Orono Tiny](https://huggingface.co/Mori-kamiyama/orono-tiny)」の独立 Rust クレート実装です。

> 現在のステータス: **E2E OCR・任意 `download` feature・評価ハーネスまで完了（PBI-001〜008 完了）**。設計の詳細は [設計書](docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md) を、実装計画は [pbi/README.md](pbi/README.md) を参照してください。

## 特徴

- **縦書き・横書き混在対応**: 行検出器 `koume_int8_light.onnx` と縦横別行認識器 `kibinago_v_int8.onnx` / `kibinago_h_int8.onnx` の 2 段階パイプライン
- **軽量モデル（合計 約 21.96 MB）**: 検出・縦認識・横認識・語彙（8,707 文字 + CTC blank）の 4 ファイル合計で 30 MB 未満
- **純 Rust 既定ビルド**: 既定ビルドは純 Rust で完結し、ネイティブ依存（`ort`）や自動ダウンロード機能（`download`）は任意の Cargo feature として分離
- **OpenCV 非依存の前処理・後処理**: Letterbox・PSE・輪郭抽出・最小外接回転矩形・射影変換・CTC デコードを純 Rust で実装
- **読み順整序は呼び出し側へ委譲**: 検出・認識した生の行（`quad`、`polygon`、`orientation`、スコア付き）を返し、既存のレイアウト整序エンジン（例: `pdfukei`）と疎結合に統合可能
- **オフライン優先＋SHA-256 検証**: 既定でローカルディレクトリまたはメモリ上のバイト列からモデルを読み込み、公式マニフェストの固定 SHA-256 と照合

## 使い方

```rust
use orono_tiny::{OronoConfig, OronoOcr};

let image = image::open("page.png")?;
let mut ocr = OronoOcr::from_dir("./orono-tiny-models", OronoConfig::default())?;
ocr.warmup()?;

let lines = ocr.recognize(&image)?;
for line in lines {
    println!(
        "[{:?}] ({:.2}/{:.2}) {}",
        line.orientation,
        line.detection_score,
        line.recognition_confidence,
        line.text
    );
}
```

検出と認識を分けて呼び出す 2 段階 API（`detect` / `recognize_detected`）も提供します。

## 推論ランタイム

- 既定（`default = ["tract"]`）: 純 Rust の `tract-onnx` バックエンド。C/C++ 依存なしでビルド・実行できます。
- 任意（`--features ort`）: ネイティブ ONNX Runtime バックエンド。実行時に `ORT_DYLIB_PATH` で `libonnxruntime` を指す必要があり、未設定・不適合の場合はパニックせず `OronoError::BackendInit` を返します。`OronoConfig { runtime: RuntimeKind::Ort, intra_threads: Some(n), .. }` で選択します。

## モデルの入手と検証

本リポジトリはモデル重みバイナリを同梱しません。以下の 4 ファイルを [Hugging Face (`Mori-kamiyama/orono-tiny`)](https://huggingface.co/Mori-kamiyama/orono-tiny) から取得してディレクトリに配置するか、任意の `download` feature 経由で取得します。

- `koume_int8_light.onnx`（9.59 MB）
- `kibinago_v_int8.onnx`（6.16 MB）
- `kibinago_h_int8.onnx`（6.16 MB）
- `vocab.json`（51.8 KB）

### 手動取得（既定・完全オフライン）

```sh
hf download Mori-kamiyama/orono-tiny \
  koume_int8_light.onnx kibinago_v_int8.onnx kibinago_h_int8.onnx vocab.json \
  --local-dir ./orono-tiny-models
```

既定ではロード時に公式 `manifest.json` 準拠の SHA-256 ダイジェストを自動検証します。

### 自動取得（任意 `--features download`）

`download` feature（`ureq` + `rustls`、OpenSSL・`tokio` 非依存）を有効にすると、Hugging Face の固定コミットリビジョン（`c099dc2d03286baaf9605e90c12b2843df8b488c`）から初回取得→同一ディレクトリ `.part` 一時書き込み→SHA-256 検証→アトミックリネームでキャッシュへ保存します。2 回目以降はキャッシュが検証済みであればネットワーク通信なしでロードされます。

```rust
#[cfg(feature = "download")]
let mut ocr = orono_tiny::OronoOcr::from_pretrained(None, orono_tiny::OronoConfig::default())?;
```

キャッシュディレクトリの解決優先順位:

1. `from_pretrained(Some(dir), ...)` の明示引数
2. 環境変数 `ORONO_CACHE_DIR`
3. OS 標準キャッシュ配下（`<os_cache>/orono-tiny/<revision>`）

## 制限事項（上流モデル仕様）

- 日本語の活字文書向けです。手書き・くずし字・縁取り装飾文字・表の構造復元・数式の LaTeX 化は対象外です。
- 図・表・数式の領域を誤って行として検出する場合があります。
- ルビ（ふりがな）付きの縦書きページでは、本文行は保全される一方でルビ文字列が独立した細い縦書き行として検出される傾向があります（詳細は [評価レポート](docs/eval/2026-12-12-ppocrv6-comparison.md) 参照）。
- 読み順の整序（XY-Cut / Koruri）は本クレートに含みません。

## ロードマップ

詳細なバックログは [pbi/README.md](pbi/README.md) を参照してください。

1. クレート骨組み・公開 API 型定義・CI 基盤（PBI-001）
2. Phase 0 スパイク: INT8 ONNX 演算子検査および `tract-onnx` 互換性・性能検証（PBI-002）
3. モデルローダと SHA-256 検証（PBI-003）
4. Koume 行検出・Kibinago 行認識の純 Rust パイプライン（PBI-004, PBI-005）
5. 推論バックエンド本実装と E2E 統合（PBI-006）
6. 任意 `download` feature（PBI-007）
7. PP-OCRv6 比較評価ハーネスと採用判定（PBI-008）
8. 初回リリースおよび `pdfukei` 連携ガイド整備（PBI-009）

## ライセンスと帰属

- 本リポジトリのコードは **MIT License** または **Apache License 2.0** のデュアルライセンス（`MIT OR Apache-2.0`）です。詳細は [LICENSE-MIT](LICENSE-MIT) および [LICENSE-APACHE](LICENSE-APACHE) を参照してください。
- 上流の推論参照コード（[Mori-kamiyama/orono-ocr](https://github.com/Mori-kamiyama/orono-ocr)）およびモデル重み（[Mori-kamiyama/orono-tiny](https://huggingface.co/Mori-kamiyama/orono-tiny)）は MIT License で配布されています。
- 第三者コード・初期重み・学習データの来歴や利用条件（日本国著作権法第30条の4に関する注記等）については [NOTICE](NOTICE) および上流の `DATASETS.md` を必ず確認してください。

## コントリビューション・セキュリティ

- コントリビューション手順は [CONTRIBUTING.md](CONTRIBUTING.md) を参照してください。個人情報や権利未処理の実スキャン画像をリポジトリや PR に含めないでください。
- セキュリティ報告は [SECURITY.md](SECURITY.md) を参照してください。
