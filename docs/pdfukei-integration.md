# `pdfukei` 連携・アダプタ実装ガイド

本ドキュメントは、`pdfukei`（日本語スキャン PDF 向け CLI/GUI）から `orono-tiny` を任意 Cargo feature 経由のプラガブル OCR バックエンドとして組み込むための最小手順と設計上の注意点をまとめたガイドです。

コンパイルおよび単体テスト検証済みの参照コードは [`examples/pdfukei_adapter.rs`](../examples/pdfukei_adapter.rs) にあります。

---

## 1. Cargo feature の配線（`pdfukei` 側）

`pdfukei` の既定ビルドへ不要な依存を増やさないよう、`orono-tiny` は任意依存＋専用 feature として追加します。

```toml
# pdfukei/Cargo.toml（例）
[dependencies]
orono-tiny = { git = "https://github.com/armaniacs/orono-tiny-rs", tag = "v0.2.8", optional = true }

[features]
# 純 Rust の tract バックエンドのみを有効化（既定オフ）
ocr-orono = ["dep:orono-tiny"]
# 任意: 初回自動ダウンロードを有効化（ureq + rustls、OpenSSL/tokio 非依存）
ocr-orono-download = ["ocr-orono", "orono-tiny/download"]
# 任意: ネイティブ ONNX Runtime（動的ロード）を有効化
ocr-orono-ort = ["ocr-orono", "orono-tiny/ort"]
```

---

## 2. 型マッピング（`orono_tiny::TextLine` → `pdfukei::OcrRawLine`）

`orono-tiny` は `pdfukei` の内部トレイトに依存しない独立型を返します。アダプタ側で以下のように薄く変換します。

| `pdfukei::OcrRawLine` フィールド | `orono_tiny::TextLine` からの変換 | 備考 |
|---|---|---|
| `text: String` | `line.text` | CTC Greedy Decode 後の行文字列 |
| `confidence: f64` | `f64::from(line.recognition_confidence)` | 非 blank 採用フレームの softmax 確率平均 `[0.0, 1.0]` |
| `quad: [[f64; 2]; 4]` | `line.quad.map(\|[x, y]\| [f64::from(x), f64::from(y)])` | 元画像座標系、`+x` 最接近辺から時計回り 4 点 |
| `polygon: Vec<[f64; 2]>` | `line.polygon.iter().map(\|&[x, y]\| [f64::from(x), f64::from(y)]).collect()` | PSE 外輪郭の多角形近似（元画像座標系） |
| 縦横判定補助（任意） | `line.orientation == Orientation::Vertical` | Koume 回転矩形の縦横比から算出済み |

---

## 3. `warmup_once(width, height)` の注意点

`pdfukei` の `OcrBackend::warmup_once(&mut self, width: u32, height: u32)` はページ寸法を受け取りますが、Orono Tiny の行検出器（Koume）は常に **`1024x1024` 固定キャンバス** へレターボックスして推論します。

したがって、アダプタ側では:

- `width` / `height` 引数は無視し、初回呼び出し時のみ `OronoOcr::warmup()` を 1 回実行する（`warmed_up: bool` フラグで冪等化）。
- `OronoOcr::warmup()` は Koume の 1024x1024 検出と、Kibinago 縦・横の代表的なフレーム長バケットを事前実行して `tract` のプラン具体化・最適化コストを初回ページ前に吸収します。

---

## 4. 読み順整序とルビ（ふりがな）の扱い

### 4.1 読み順整序

`orono-tiny` 本体は読み順整序（XY-Cut / Koruri）を内蔵せず、検出・認識した生の行配列 `Vec<TextLine>` を返します。変換後の `Vec<OcrRawLine>` をそのまま `pdfukei` 側の既存読み順整序エンジンへ渡してください。

### 4.2 ルビ（ふりがな）行のフィルタリング指針

合成縦書き評価（[評価レポート](eval/2026-12-12-ppocrv6-comparison.md)）の実測では、本文行は誤読 0 文字で保全される一方、本文の約 43% 幅のルビ（ふりがな）箇所の 92.3% が独立した細い `Orientation::Vertical` 行として検出されました。

`pdfukei` で検索用透明テキスト層にルビを含めたくない場合は、`TextLine.quad`（または変換後の `OcrRawLine.quad`）の短辺長（`quad_short_side`）を用いて以下の後処理フィルタを任意オプションとして挟めます。

1. ページ内の縦書き行の短辺長中央値 `median_w` を求める。
2. `short_side < 0.6 * median_w` かつ直左に本文行が存在する短い縦書き行をルビ候補として除外（または別レイヤー扱い）する。

---

## 5. ランタイム選択とモデル配置

| ユースケース | 推奨設定 | 備考 |
|---|---|---|
| 配布の容易さ・完全純 Rust 優先 | `OronoConfig::default()`（`RuntimeKind::Tract`） | 外部 DLL/dylib 不要。Apple M1 `--release` の合成 10 頁で 1 頁中央値 313.0 ms（2026-12-23、v0.2.8） |
| 大量ページの高速処理優先 | `RuntimeKind::Ort` + `intra_threads: Some(4)`（`--features ort`） | 実行時に `ORT_DYLIB_PATH` で `libonnxruntime` を指定。約 0.68 秒/頁は初期比較時点の値で、現行版での再計測が必要 |
| モデル事前同梱・完全オフライン | `OronoOcr::from_dir(dir, config)` | 既定で公式 SHA-256 を検証 |
| 初回起動時自動取得 | `OronoOcr::from_pretrained(cache_dir, config)`（`--features download`） | 固定 HF コミットから取得→SHA-256 検証→同一 FS アトミックリネーム |

利用側アプリのビルド設定（release の LTO や、dev での依存クレート最適化）は [README の「性能を引き出すビルド設定」](../README.md#性能を引き出すビルド設定) を参照してください。

---

## 6. 参照サンプルの検証コマンド

```sh
cargo test --example pdfukei_adapter
cargo run --example pdfukei_adapter
```
