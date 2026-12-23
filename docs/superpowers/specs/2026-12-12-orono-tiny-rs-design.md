# Orono Tiny Rust 実装 (`orono-tiny-rs`) 設計書

- 作成日: 2026-12-12
- 対象リポジトリ: `https://github.com/armaniacs/orono-tiny-rs`
- クレート名（予定）: `orono-tiny`
- ライセンス（予定）: `MIT OR Apache-2.0`
- ステータス: Approved（Phase 0 スパイク完了・`docs/adr/0001-runtime-selection.md` で既定 `tract` + 任意 `ort` 確定）

## 1. 背景と目的

日本語スキャン PDF 向け CLI/GUI「pdfukei」（Rust、Apache-2.0）は、現行の `pure-onnx-ocr`（PP-OCRv6、`tract-onnx` 経由）に加えて OCR エンジンをプラガブル化する改修を進めている。新しい OCR 候補として軽量・日本語縦横混在対応モデル群「Orono Tiny」を採用するため、まず独立した Rust クレートとして本リポジトリで設計・実装・評価する。

`pdfukei` は後から任意の Cargo feature 経由のアダプタで本クレートを呼び出すため、本クレートの公開 API は `pdfukei` の内部トレイトに依存しない自前の型で設計する。

### 設計上の制約

- 既定ビルドは **純 Rust** でビルドできること（ネイティブ依存を持つ `ort` などは Cargo feature で任意にする）
- 商用利用に支障がないライセンスのみを採用すること
- 秘密情報・個人データ・私物スキャン画像をリポジトリに含めないこと
- モデル合計サイズ（検出＋認識＋語彙）は **30 MB 未満** を維持すること

## 2. 一次情報に基づく事実確認

### 2.1 配布元と一次出典

- モデル重み（Hugging Face）: `https://huggingface.co/Mori-kamiyama/orono-tiny`
  - 確認ファイル: `README.md`、`manifest.json`、`weights-manifest.json`、`vocab.json`、`DATASETS.md`、`NOTICE`、Hugging Face tree API
- 公式推論実装（GitHub）: `https://github.com/Mori-kamiyama/orono-ocr`
  - 確認ファイル: `packages/orono-ocr/src/orono_ocr/_pipeline.py`、`_pse.py`、`_ndl_block_xy_cut.py`、`packages/orono-ocr-web/src/{index,letterbox,pse,rotated_quad,ctc}.mjs`、`packages/orono-ocr-web/test/fixtures/onnx-io-contract.json`

### 2.2 モデル一覧・サイズ・SHA-256・ライセンス

| ファイル | 役割 | 形式・精度 | サイズ (Bytes) | SHA-256 (`manifest.json`) | 本クレートでの採用 |
|---|---|---|---|---|---|
| `koume_int8_light.onnx` | 行検出 (`orono-det`, 2.3M params) | ONNX INT8 | 9,587,246 (約 9.59 MB) | `a4ff316e1589d714961e9cab3c95c884ecc2a5765f5fad72c517ceaf92b6750e` | 必須 |
| `kibinago_v_int8.onnx` | 縦書き行認識 (`orono-rec`, 2.06M params) | ONNX INT8 | 6,161,308 (約 6.16 MB) | `fbfe4b4e2830350772d9c169083cddb530f8343672651c5fde6d7fea45d0ef94` | 必須 |
| `kibinago_h_int8.onnx` | 横書き行認識 (`orono-rec`, 縦と同一重みから別エクスポート・別較正) | ONNX INT8 | 6,161,593 (約 6.16 MB) | `f64c19aed6794bbdde06f903adea7f34d7ea82177d957d68275e6237f7ae7cb6` | 必須 |
| `vocab.json` | 認識語彙（8,707 文字 + CTC blank） | JSON | 51,837 (約 51.8 KB) | `14e1a00790f8665b46f05ed118340a22baa266490b63f48f75a1d9f311c4815e` | 必須 |
| `koruri_o1o6nogata_gold107_o7.fp32.onnx` | 学習済み読み順 (`orono-order`, 7.2M params) | ONNX FP32 | 26,915,885 (約 26.92 MB) | `43fda8878016c4644df337a7f1f71ce2cb74b92b3fb7e9e471f4d8965efc59ce` | 不採用（対象外） |

- 必須 4 ファイルの合計は **21,961,984 B（約 21.96 MB / 20.94 MiB）** であり、30 MB 未満の目標を満たす。`koruri` を含めると約 48.88 MB となり超過する。
- Hugging Face で配布される ONNX は上記 INT8（Koume/Kibinago）と FP32（Koruri）のみである。FP32 の Koume/Kibinago は PyTorch 用 `pytorch/fp32/*.safetensors` のみ配布されており、FP32 ONNX は配布されていない。
- **ライセンスと商用利用上の注記**
  - 上流推論コード（`orono-ocr`）およびモデル重み（`orono-tiny`）はいずれも **MIT License** で配布されている。
  - 上流 `NOTICE` に記載された関連帰属: RepViT-M0.6 初期重み・OpenOCR FPN・SegHist LEM は Apache-2.0、JS 版の OpenCV 4.11 アルゴリズム移植は BSD-3-Clause、NDLOCR-Lite ブロック XY-cut は **CC BY 4.0**（本クレートでは読み順を非内蔵とするため CC BY 4.0 コードは取り込まない）。
  - `DATASETS.md` / `NOTICE` の注記: 学習データ本体は一切非同梱だが、学習データに `LLM-jp PDF Collection v1`（日本国著作権法第30条の4に基づく情報解析として利用。日本国外での扱いは各国法令に依存と明記）、`FinePDFs/Common Crawl`、`ETL9B` 等が含まれる。制作者は「重み単独配布を一律に禁じる明文は確認していないが、包括的な権利保証は付与しない」と記載しているため、本クレートの `README.md` および `NOTICE` にもこの参照先を明記する。

### 2.3 入出力テンソル・前処理・後処理・語彙

#### 行検出器: `koume_int8_light.onnx`

- **入力**
  - `x`: `[1, 3, 1024, 1024]` (`tensor(float)`)
  - `valid`: `[1, 1024, 1024]` (`tensor(bool)`)
- **出力**
  - `text_logits`: `[1, 2, 1024, 1024]` (`tensor(float)`) — ch0 が行全体マスク logit、ch1 が縮小コアカーネル logit
  - `lem` (`[1, 64, 256, 256]`)、`page_tokens` (`[1, 8, 64]`)、`image_logits` (`[1, 1, 256, 256]`) — すべて `tensor(float)`。読み順モデル Koruri 専用のため、検出のみの実行では `text_logits` のみ要求すればよい
- **前処理**（出典: `_pipeline.py`, `letterbox.mjs`）
  1. `scale = 1024 / max(height, width)` とし、`nh = max(1, round_half_to_even(height * scale))`、`nw = max(1, round_half_to_even(width * scale))` を算出する。
  2. RGB 画像を `(nw, nh)` へ `INTER_AREA` 相当でリサイズし、`1024x1024` の白（RGB 255）キャンバスの左上に配置する。
  3. 白パディング**後**に ImageNet 正規化 `(px / 255.0 - MEAN) / STD`（`MEAN = [0.485, 0.456, 0.406]`、`STD = [0.229, 0.224, 0.225]`）を適用し、NCHW へ並べ替える。
  4. `valid` は有効画素領域を表す分離最近傍アフィンマスク（`[1, 1024, 1024]` bool）を生成する。
- **後処理**（出典: `_pipeline.py`, `_pse.py`, `pse.mjs`, `contour.mjs`, `rotated_quad.mjs`）
  1. `text_logits[0, :2]` を `logit > 0`（= `sigmoid > 0.5`）かつ `valid` で 2 値化し、`core &= full` とする。
  2. 前景確率 `sigmoid(max(logits[0], 0))` を算出する。
  3. **PSE（Progressive Scale Expansion）**: `core` の 4 近傍連結成分（`min_area = 8`）を種とし、FIFO BFS（上下左右順）で `full` 領域へ拡張する。
  4. 各成分内の平均確率スコアが `min_score = 0.85` 未満の領域を除外する。
  5. 外輪郭を抽出し、`approxPolyDP`（`epsilon = 0.002 * arcLength`）で多角形近似する（頂点数 `>= 3`、キャンバス上の幅・高さ `>= 2`）。
  6. 最小外接回転矩形（`minAreaRect`）で 4 点 `quad` を求め、`+x` 方向へ最も近い辺を先頭に時計回りで整列する。
  7. **書字方向判定**: `norm(quad[3] - quad[0]) < norm(quad[1] - quad[0])` なら `Horizontal`、それ以外は `Vertical` とする。
  8. 逆レターボックス行列で `quad`（および本クレートでは `polygon` も）を元画像座標へ写像し、`[0, width - 1] x [0, height - 1]` へクリップする（面積 `< 1` は除外）。

#### 行認識器: `kibinago_v_int8.onnx` / `kibinago_h_int8.onnx`

- **入力**
  - `kibinago_v_int8.onnx`（縦書き）: `x` `[batch, 1, length, 64]` (`tensor(float)`)
  - `kibinago_h_int8.onnx`（横書き）: `x` `[batch, 1, 64, length]` (`tensor(float)`)
  - いずれも `length = frames * 16`（16px 単位に切り上げパディング）
- **出力**
  - `logits`: `[batch, floor(floor(floor(floor(length/2 - 1/2)/2)/2)/2) + 1, 8708]` (`tensor(float)`)（デコード時は元の行のフレーム数 prefix、`steps.min(original_frames)` を使用）
- **前処理**（出典: `_pipeline.py`, `ctc.mjs`）
  1. ページ RGB 画像を BT.601 係数でグレースケール化する。
  2. 各行の回転 `quad` に対し、短辺が `64px` になるスケールで幅・高さ（`max(2, round_half_to_even(dim * scale))`）を求め、射影変換（バイリニア、境界値 `255` 白）で正立切り出しする。
  3. 長辺を 16 の倍数へ切り上げて `frames = ceil(long_side / 16)` とし、白背景 `0.0` でパディングしたテンソルへ `1.0 - pixel / 255.0`（白=0.0、黒インク=1.0）を格納する。
  4. 同一 `(orientation, 8 フレームバケット)` の行を `min(max_batch_size, ceil(グループ行数 / 認識器並列度))` 行ずつまとめて推論する。ただし mixed グループで行数が並列度以下の場合は、バケット利得を残すため分割せず 1 バッチにまとめる。元の行長は同じバケット内で異なってよい。同時実行するリクエスト数は内部メモリ予算（256 MiB、作業メモリ係数 6）で制限される（§3.1）。
- **後処理**
  - CTC Greedy Decode: 各ステップで `argmax` を取り、連続重複を圧縮し、index `0`（blank）を除去して文字列化する。
  - 非有限 logits（`NaN` / `±Infinity`）は `OronoError::Inference` として拒否する（PBI-31）。文字を無言で欠落させないため。有限 logits の出力は現行どおり。
  - 上流 Python/JS 実装は行ごとの認識信頼度（`confidence`）を算出していない（`None` / `null`）。本クレートでは CTC デコード時に採用した非 blank フレームの softmax 最大確率の平均を `recognition_confidence` として算出する。

#### 語彙 (`vocab.json` 実測)

- 合計 **8,708 エントリ**: `vocab[0] = ""`（CTC blank）＋ **8,707 文字**。
- 文字種内訳: 漢字 7,619（サロゲートペア領域の外字含む）、記号・約物等 694、カタカナ 112、全角・半角互換 96、ASCII 95、ひらがな 91。

### 2.4 縦書き・横書き・ルビ・段組みの対応状況と不明点

- **縦書き・横書き**: 混在ページおよび回転行に対応。Koume の回転 `quad` から行ごとに `Vertical` / `Horizontal` を判定し、対応する Kibinago グラフへ振り分ける。
- **ルビ（ふりがな）**: **合成縦書き評価で実測済み（実スキャン書籍はローカル追加確認要）**。本文 44px に対し 19px のルビを配置した合成ページ評価（[比較レポート](../../eval/2026-12-12-ppocrv6-comparison.md)）では、本文 8/8 行は誤読 0 文字で保全された一方、ルビ箇所の 92.3%（24/26 箇所）が独立した細い縦書き行（`Orientation::Vertical`）として検出・認識された。呼び出し側（`pdfukei`）では `TextLine.quad` の短辺幅比でルビ候補行を除外・分離できる。
- **段組み**: Koume の行検出自体は段組み内の各行を検出可能。ただし段組みの読み順解決は読み順段（Koruri / NDLOCR-Lite ブロック XY-cut、または呼び出し側）の責務であり、本クレート（検出＋認識のみ）は段組み構造や読み順を保証しない。
- **明記された制限**: 日本語活字文書向け。手書き・くずし字・縁取り装飾文字・表の構造復元・数式の LaTeX 化は対象外。図・表・数式の領域は誤って行として拾うことがある。
- **INT8 ONNX 内部演算子一覧（Phase 0 スパイク実測済み）**: 全 3 モデルとも IR version 8・producer `onnx.quantize 0.1.0`・標準 `ai.onnx` opset 17 の QDQ（`QuantizeLinear` + `DequantizeLinear`）構成であり、`com.microsoft::*` カスタム演算子や `QLinearConv`/`ConvInteger`/`MatMulInteger`/`DynamicQuantizeLinear` は未使用。全演算子カウントおよび `tract-onnx 0.23.11` / `ort 2.0.0-rc.15` 実行結果は [ADR 0001](../../adr/0001-runtime-selection.md) を参照。

## 3. アーキテクチャと推論ランタイム方針

### 3.1 ランタイム抽象化と Cargo feature 設計

既定ビルドの純 Rust 制約と INT8 量子化モデルの互換性・速度要件を両立するため、ONNX 推論実行を内部トレイトで抽象化する。

```rust
pub(crate) struct RecognizerBatch {
    pub orientation: Orientation,
    pub batch: usize,
    pub frames: usize,
    pub input: Vec<f32>,
}

pub(crate) trait InferenceBackend: Send {
    fn run_detector(
        &mut self,
        x: &[f32],      // [1, 3, 1024, 1024]
        valid: &[bool], // [1, 1024, 1024]
    ) -> Result<Vec<f32>, OronoError>; // text_logits [1, 2, 1024, 1024]

    fn run_recognizer(
        &mut self,
        orientation: Orientation,
        batch: usize,
        frames: usize,
        x: &[f32], // [batch, 1, frames*16, 64] or [batch, 1, 64, frames*16]
    ) -> Result<(usize, Vec<f32>), OronoError>; // (time_steps, logits [batch * T * 8708])

    /// Maximum number of independent recognizer batches this backend can run
    /// concurrently. The default is serial (`1`).
    fn recognizer_parallelism(&self) -> usize;

    /// Runs independent requests, returning results in request order. The
    /// default implementation is serial; thread-safe backends such as `tract`
    /// override it with bounded scoped workers.
    fn run_recognizer_batches(
        &mut self,
        batches: Vec<RecognizerBatch>,
    ) -> Vec<Result<(usize, Vec<f32>), OronoError>>;
}
```

`recognize_lines` は `(orientation, 8 フレームバケット)` ごとに `RecognizerBatch` を組み、`min(max_batch_size, ceil(グループ行数 / recognizer_parallelism))` 行ずつに分割する。ただし mixed グループで行数が並列度以下の場合は、バケット利得を残すため分割せず 1 バッチにまとめる。さらに呼び出し側で `inflight = min(parallelism, 256 MiB / estimated_request_bytes)` を計算し、`inflight` 件ずつ `run_recognizer_batches` へ渡す。`estimated_request_bytes` は packed 入力＋logits に作業メモリ係数 `6` を掛けた推定値で、バッチ構成・パディング幅・出力は `inflight` に依存しない。`inflight` は 1 未満にならないため、単一リクエスト自体が予算を超える場合はそれを上限できない。実測は [評価レポート](../../eval/2026-12-12-ppocrv6-comparison.md) §10.6 を参照。

#### 想定 Cargo features

- `default = ["tract"]`（スパイク合格時。純 Rust でビルド・推論可能）
- `tract`: 純 Rust ONNX 推論（`tract-onnx`）
- `ort`: ONNX Runtime ネイティブ推論（`ort` クレート。任意オプトイン）
- `download`: Hugging Face からの初回モデル自動ダウンロード＋SHA-256 検証（純 Rust `ureq` + `rustls`、async ランタイム非依存）

### 3.2 スパイク結果による分岐方針

Phase 0 スパイク（セクション 6）の結果に応じて最終的なランタイム構成を確定する。

1. **`tract` が合格した場合（目標構成）**
   - `default = ["tract"]`（純 Rust 単体で推論完結）＋任意 `feature = "ort"`（高速ネイティブ選択肢）の二本立てとする。
2. **`tract` が未対応量子化演算子または実用外の速度/精度劣化で不合格となった場合**
   - 既定ビルドの純 Rust コンパイル制約は維持したまま、以下のいずれかを設計改定（ADR）で選定する。
     - **分岐 2-A**: 既定（純 Rust）は型・モデル検証・前処理・後処理・拡張バックエンド境界のみを提供し、ONNX 推論実行は `feature = "ort"` に委ねる。
     - **分岐 2-B**: 上流の FP32 `pytorch/fp32/*.safetensors` を元に、純 Rust 推論（`tract` 向け FP32 ONNX 変換または `candle`/`burn` 実装）の現実性（サイズ・速度・保守コスト）を再評価する。

### 3.3 前処理・後処理の純 Rust 実装

OpenCV へのネイティブ依存を避けるため、前処理・後処理はすべて純 Rust で実装する。公式リポジトリの `packages/orono-ocr-web/src/`（`letterbox.mjs`、`pse.mjs`、`contour.mjs`、`rotated_quad.mjs`、`ctc.mjs`）が OpenCV 4.11 の数値規約に一致させた純 JS 実装とゴールデンフィクスチャ（`golden.json`, `rotated-tiny.json`）を提供しているため、これを参照実装として数値パリティを検証しながら移植する。

### 3.4 読み順整序を持たない設計判断

本クレートは **読み順整序（XY-Cut / Koruri）を内蔵せず、検出・認識した生の行（`Vec<TextLine>`）のみを返す**。

- `pdfukei` 側に縦書き判定込みの読み順整序が既にあり、責務重複を避けられる。
- 上流 NDLOCR-Lite ブロック XY-cut の移植に伴う CC BY 4.0 コードの混入を防ぎ、コードベースを `MIT OR Apache-2.0` に保てる。
- `koruri`（26.92 MB）を除外することでモデル合計 21.96 MB（30 MB 未満目標）を維持できる。
- `TextLine` は `quad`・`polygon`・`orientation` を保持するため、将来別クレートまたは任意 feature で読み順整序を外付けする拡張性を損なわない。

## 4. 公開 API 設計

`pdfukei` の内部トレイトに引きずられない独立した API とする。推論メソッドは `&mut self` を取る（`ort` v2 の `Session::run(&mut self, ...)` と整合し、不要な内部 `Mutex` を避けるため）。

### 4.1 コア型

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Orientation {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone)]
pub struct DetectedLine {
    pub quad: [[f32; 2]; 4],    // 元画像座標系、+x 最接近辺から時計回り 4 点
    pub polygon: Vec<[f32; 2]>, // 元画像座標系、PSE 輪郭の多角形近似
    pub orientation: Orientation,
    pub detection_score: f32,   // PSE 領域の平均確率 [0.0, 1.0]
}

#[derive(Debug, Clone)]
pub struct TextLine {
    pub text: String,
    pub orientation: Orientation,
    pub quad: [[f32; 2]; 4],
    pub polygon: Vec<[f32; 2]>,
    pub detection_score: f32,
    pub recognition_confidence: f32, // CTC 採用非 blank フレームの softmax 確率平均 [0.0, 1.0]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RuntimeKind {
    Tract,
    Ort,
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct OronoConfig {
    pub runtime: RuntimeKind,
    pub det_score_threshold: f32, // 既定: 0.85
    pub det_min_area: usize,      // 既定: 8
    pub max_batch_size: usize,    // 既定: 32
    pub verify_sha256: bool,      // 既定: true
    pub intra_threads: Option<usize>,       // ort のみ
    pub plan_cache_capacity: Option<usize>, // tract のみ
    pub detector_threads: Option<usize>,    // tract のみ
    pub exclude_ruby_lines: bool,           // 既定: false
    pub exact_frame_width: bool,           // 既定: false
    pub page_memory_budget_bytes: Option<usize>, // 既定: None（上限なし）
}
```

### 4.2 エントリポイント（2 層 API）

```rust
pub struct ModelBytes<'a> {
    pub detector_onnx: &'a [u8],
    pub recognizer_vertical_onnx: &'a [u8],
    pub recognizer_horizontal_onnx: &'a [u8],
    pub vocab_json: &'a [u8],
}

pub struct OronoOcr { /* internal backend + vocab + config */ }

impl OronoOcr {
    /// ユーザー指定ディレクトリから 4 ファイルを読み込み、既定で SHA-256 検証する（完全オフライン）。
    pub fn from_dir(dir: impl AsRef<Path>, config: OronoConfig) -> Result<Self, OronoError>;

    /// メモリ上のバイト列から直接初期化する（任意埋め込み・テスト用途）。
    pub fn from_bytes(bundle: ModelBytes<'_>, config: OronoConfig) -> Result<Self, OronoError>;

    /// 初回実行時に Hugging Face 固定リビジョンからキャッシュへダウンロード＋SHA-256 検証する。
    #[cfg(feature = "download")]
    pub fn from_pretrained(cache_dir: Option<PathBuf>, config: OronoConfig) -> Result<Self, OronoError>;

    /// モデルと代表的なフレーム長をウォームアップする。
    pub fn warmup(&mut self) -> Result<(), OronoError>;

    /// 1 発実行: ページ画像から行検出＋行認識を行い、生の行一覧を返す。
    pub fn recognize(&mut self, image: &image::DynamicImage) -> Result<Vec<TextLine>, OronoError>;

    /// 段階実行 (1): 行検出のみ実行する。
    pub fn detect(&mut self, image: &image::DynamicImage) -> Result<Vec<DetectedLine>, OronoError>;

    /// 段階実行 (2): 検出済み行群に対して行認識のみ実行する。
    pub fn recognize_detected(
        &mut self,
        image: &image::DynamicImage,
        lines: &[DetectedLine],
    ) -> Result<Vec<TextLine>, OronoError>;
}

/// 複数ページ同時処理のオプション。
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PagesOptions {
    pub concurrency: usize, // 既定: 2
}

impl OronoOcr {
    /// 共有参照 (&self) で呼べる版。複数スレッドから同一エンジンを共有できる。
    pub fn recognize_shared(&self, image: &image::DynamicImage) -> Result<Vec<TextLine>, OronoError>;
    pub fn detect_shared(&self, image: &image::DynamicImage) -> Result<Vec<DetectedLine>, OronoError>;
    pub fn recognize_detected_shared(
        &self,
        image: &image::DynamicImage,
        lines: &[DetectedLine],
    ) -> Result<Vec<TextLine>, OronoError>;

    /// 複数ページを同時処理する（結果は入力順）。
    pub fn recognize_pages<P, I>(
        &self,
        pages: I,
        options: &PagesOptions,
    ) -> Vec<Result<Vec<TextLine>, OronoError>>;

    /// 完了順にコールバックへ渡す版（`ControlFlow::Break` で新規ページを停止）。
    pub fn recognize_pages_with<P, I, F>(&self, pages: I, options: &PagesOptions, sink: F);

    /// 現在の設定を返す。
    pub fn config(&self) -> &OronoConfig;
}
```

### 4.3 `pdfukei` 側アダプタとの対応関係

`pdfukei` は任意 Cargo feature で本クレートへ依存し、次のように薄く変換する。

| `pdfukei::OcrRawLine` | `orono_tiny::TextLine` からの変換 |
|---|---|
| `text: String` | `line.text` |
| `confidence: f64` | `line.recognition_confidence as f64`（または `detection_score` との合成） |
| `quad: [[f64; 2]; 4]` | `line.quad.map(|[x, y]| [x as f64, y as f64])` |
| `polygon: Vec<[f64; 2]>` | `line.polygon.into_iter().map(|[x, y]| [x as f64, y as f64]).collect()` |

## 5. モデル配布と整合性検証

- **既定（完全オフライン・ネットワーク依存ゼロ）**
  - `from_dir` はディレクトリ内の `koume_int8_light.onnx`、`kibinago_v_int8.onnx`、`kibinago_h_int8.onnx`、`vocab.json` を読み込み、`verify_sha256 == true` の場合はクレート内にピン留めした公式 `manifest.json` の SHA-256 ダイジェストと照合する。
  - 破損・改ざん・別版ファイルはロード時に `OronoError::ChecksumMismatch` で即座に失敗させる。
- **任意 `feature = "download"`**
  - 純 Rust HTTP/TLS（`ureq` + `rustls`）を用い、Hugging Face `Mori-kamiyama/orono-tiny` の **固定コミットハッシュ（revision）** から 4 ファイルを取得する。
  - 一時ファイルへダウンロード → SHA-256 検証 → アトミックリネームでキャッシュディレクトリへ配置する（不完全ファイルが残らない）。
  - 既定キャッシュ先はプラットフォーム標準キャッシュディレクトリ（例: `orono-tiny/<revision>/`）とし、引数または環境変数で上書き可能にする。

## 6. Phase 0 スパイク手順と合格基準

本実装に入る前に、INT8 ONNX モデルのランタイム互換性を最小コードで検証するスパイク（PBI-002）を実施する。

### 6.1 スパイク手順

1. **ONNX グラフ静的検査**: Hugging Face から 3 つの INT8 ONNX をローカル一時ディレクトリ（リポジトリ外）へ取得し、opset バージョン、使用演算子（`op_type`）の出現一覧、入出力名・型・動的軸をダンプする。
2. **`tract-onnx` ロード・最適化検証**: `koume_int8_light.onnx`、`kibinago_v_int8.onnx`、`kibinago_h_int8.onnx` のそれぞれについて、`tract_onnx::onnx().model_for_path(...)` → 入力形状指定 → `into_optimized()` → `into_runnable()` が通るか確認する。
3. **動的長 (`frames`) 戦略の検証**: `kibinago` に対して代表的なフレーム長（例: `frames = 4, 8, 16, 32`）で、`tract` のシンボリック軸のまま実行できるか、あるいはフレーム長バケットごとの最適化プランキャッシュが必要かを確認し、最適化時間とメモリ消費を計測する。
4. **数値パリティ・速度比較**: 合成日本語ページ画像（縦書き・横書き・混在）を用い、公式 Python `orono-ocr`（`onnxruntime`）と `tract` / `ort` の間で `text_logits` 最大絶対誤差・`logits` argmax 一致率・1 頁処理時間を比較する。
5. **結果記録**: 計測結果を設計書または ADR（`docs/adr/0001-runtime-selection.md`）に記録し、セクション 3.2 の分岐を決定する。

### 6.2 スパイク合格基準（`tract` を既定ランタイムとする条件）

- 3 つの INT8 ONNX すべてが未対応演算子エラーなくロード・推論完走すること
- 公式 Python `orono-ocr` と比較して CTC 認識結果の CER 差分が **0.2pt 以下** であること
- ウォームアップ後の 1 頁あたり CPU 処理時間が実用範囲（少なくとも現行 `pure-onnx-ocr` / `tract` 同等以上）であること

## 7. 評価方法と採用合格基準（対 PP-OCRv6）

### 7.1 プライバシー保護とデータセット運用

- **リポジトリ内**: 評価ハーネス CLI（比較ツール）と、公開フォント・青空文庫等の権利クリア素材から生成する合成ページ生成手順（縦書き・横書き・混在・段組み・ルビ付き）のみを置く。
- **リポジトリ外（ローカル専用）**: 実スキャン PDF / 画像（縦書き書籍、横書きビジネス文書、縦横混在、ルビ付き縦書き、傾き・低解像度・裏写り劣化スキャン）は `.gitignore` 対象のローカルディレクトリまたはリポジトリ外パスから読み込む。

### 7.2 2 層評価と合格基準（バランス型）

| 評価層 | 比較対象 | 計測指標 | 合格基準 |
|---|---|---|---|
| 層 1: 上流パリティ | 公式 Python `orono-ocr` (`onnxruntime`) | 検出行数・quad IoU・文字列 CER 差分 | `ort` 版は原則一致、`tract` 版も CER 差分 **≤ 0.2pt** |
| 層 2: 縦書き精度 | `pdfukei` 現行 PP-OCRv6 (`pure-onnx-ocr`) | 共通読み順整序後のページ全文 CER | **PP-OCRv6 より改善**（CER 低下） |
| 層 2: 横書き精度 | `pdfukei` 現行 PP-OCRv6 | 共通読み順整序後のページ全文 CER | **PP-OCRv6 と同等水準**（CER 悪化 ≤ +1.0pt 以内） |
| 層 2: CPU 速度 | `pdfukei` 現行 PP-OCRv6 | ウォームアップ後の 1 頁中央値・p95（ms/page） | **PP-OCRv6 より高速**（目標 1.5〜2 倍以上、最低でも同等以上） |
| 層 2: ルビ・図表耐性 | 定性＋誤検出件数集計 | ルビ・図表領域の過剰検出・本文破壊の有無 | 本文読解を破壊する致命的誤検出がないこと（軽微な傾向は制限・調整課題として記録） |
| 資源制約 | モデル合計・メモリ | 4 ファイル合計サイズ、初回ロード時間、ピーク RSS | モデル合計 **< 30 MB**（実測 21.96 MB）、メモリ使用量が実用範囲内 |

## 8. 参照リンク

- Orono Tiny モデル配布（Hugging Face）: `https://huggingface.co/Mori-kamiyama/orono-tiny`
- Orono OCR 公式実装（GitHub）: `https://github.com/Mori-kamiyama/orono-ocr`
