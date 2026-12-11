# ADR 0001: Orono Tiny INT8 ONNX 推論ランタイム選定（Phase 0 スパイク結果）

- ステータス: Accepted
- 日付: 2026-12-12
- 関連 PBI: [2026-12-12-02-feat-int8-runtime-spike.md](../../pbi/2026-12-12-02-feat-int8-runtime-spike.md)
- 関連設計書: [2026-12-12-orono-tiny-rs-design.md](../superpowers/specs/2026-12-12-orono-tiny-rs-design.md)

## 1. 背景

`orono-tiny` は既定ビルドで **純 Rust（C/C++・OpenCV・ONNX Runtime 等のネイティブ依存なし）** を維持する制約を持つ一方、公式配布の ONNX モデル 3 つ（`koume_int8_light.onnx`、`kibinago_v_int8.onnx`、`kibinago_h_int8.onnx`）はいずれも INT8 量子化モデルである。

本実装（PBI-006）に進む前に、設計書セクション 3.2・セクション 6 に従い以下を一次実測で確認した。

1. 3 つの INT8 ONNX モデルの opset バージョン・全演算子（`op_type`）・入出力契約・動的軸
2. 純 Rust 推論エンジン `tract-onnx`（`0.23.11`）でのロード・最適化・動的フレーム長実行・数値パリティ・CPU レイテンシ・ピークメモリ
3. 任意ネイティブ候補 `ort`（`2.0.0-rc.15`, `load-dynamic`）および公式参照環境 Python `onnxruntime`（`1.25.1`）との比較

## 2. 計測環境

- ハードウェア: Apple M1（8 core, arm64）
- OS: macOS 27.2.1
- Rust: `rustc 1.100.0` / `cargo 1.100.0`（`--release` ビルド）
- Python: `3.12.11` / `onnxruntime 1.25.1`
- 検証クレート:
  - `tract-onnx 0.23.11`（ライセンス: `MIT OR Apache-2.0`, MSRV `1.91`）
  - `ort 2.0.0-rc.15`（ライセンス: `MIT OR Apache-2.0`, MSRV `1.92`, `default-features = false, features = ["std", "load-dynamic", "api-24"]`）
- 検証モデル（公式 Hugging Face `Mori-kamiyama/orono-tiny` より取得、SHA-256 は `manifest.json` と全 4 ファイル一致確認済み、git 管理外 `./orono-tiny-models/` へ配置）:
  - `koume_int8_light.onnx` (`a4ff316e...`)
  - `kibinago_v_int8.onnx` (`fbfe4b4e...`)
  - `kibinago_h_int8.onnx` (`f64c19ae...`)
  - `vocab.json` (`14e1a007...`, 8,708 エントリ, `vocab[0] == ""`)

## 3. 実測結果

### 3.1 INT8 ONNX グラフ静的検査

全 3 モデルとも **IR version 8 / producer `onnx.quantize 0.1.0` / 標準 `ai.onnx` opset 17 の QDQ（`QuantizeLinear` + `DequantizeLinear`）形式** で量子化されていた。

- `com.microsoft::*` などのカスタム演算子は **0 件**
- `QLinearConv`、`ConvInteger`、`MatMulInteger`、`DynamicQuantizeLinear` は **0 件**
- すべてのノードが標準 `ai.onnx` ドメインの演算子で構成されている

#### `koume_int8_light.onnx`

- 入力: `x: FLOAT[1, 3, 1024, 1024]`、`valid: BOOL[1, 1024, 1024]`（動的軸なし）
- 出力: `lem: FLOAT[1, 64, 256, 256]`、`page_tokens: FLOAT[1, 8, 64]`、`text_logits: FLOAT[1, 2, 1024, 1024]`、`image_logits: FLOAT[1, 1, 256, 256]`
- 総ノード数: `807`、ユニーク演算子数: `28`
- Initializer dtype 内訳: `FLOAT: 341`, `INT64: 136`, `INT8: 32`, `INT32: 8`
- 全 `op_type` 出現回数:
  `Reshape (127)`, `Mul (106)`, `Add (92)`, `Conv (91)`, `Transpose (59)`, `Div (45)`, `Gemm (44)`, `Erf (39)`, `DequantizeLinear (28)`, `MatMul (24)`, `LayerNormalization (20)`, `QuantizeLinear (16)`, `Relu (14)`, `ReduceMax (12)`, `Slice (12)`, `Gather (10)`, `ReduceMean (10)`, `Softmax (9)`, `Where (9)`, `Unsqueeze (8)`, `Resize (7)`, `Sigmoid (7)`, `Concat (5)`, `Cast (4)`, `Squeeze (3)`, `ConvTranspose (2)`, `Greater (2)`, `ReduceSum (2)`

#### `kibinago_v_int8.onnx`

- 入力: `x: FLOAT[batch, 1, length, 64]`（動的軸: `batch`, `length`）
- 出力: `logits: FLOAT[batch, floor(floor(floor(floor(length/2 - 1/2)/2)/2)/2) + 1, 8708]`
- 総ノード数: `439`、ユニーク演算子数: `34`
- Initializer dtype 内訳: `FLOAT: 168`, `INT64: 15`, `INT8: 134`, `INT32: 36`
- 全 `op_type` 出現回数:
  `DequantizeLinear (119)`, `QuantizeLinear (68)`, `Add (32)`, `Mul (29)`, `MatMul (21)`, `Unsqueeze (19)`, `Conv (18)`, `Relu (15)`, `Transpose (12)`, `Gather (11)`, `LayerNormalization (11)`, `Div (10)`, `Shape (10)`, `Slice (9)`, `Concat (8)`, `Cast (6)`, `Range (5)`, `Reshape (5)`, `Erf (4)`, `Squeeze (3)`, `Clip (2)`, `Cos (2)`, `Expand (2)`, `Pow (2)`, `Reciprocal (2)`, `ReduceL2 (2)`, `Sin (2)`, `Softmax (2)`, `Sqrt (2)`, `Sub (2)`, `ConstantOfShape (1)`, `Less (1)`, `Split (1)`, `Where (1)`

#### `kibinago_h_int8.onnx`

- 入力: `x: FLOAT[batch, 1, 64, length]`（動的軸: `batch`, `length`）
- 出力: `logits: FLOAT[batch, floor(floor(floor(floor(length/2 - 1/2)/2)/2)/2) + 1, 8708]`
- 総ノード数: `440`、ユニーク演算子数: `34`（`kibinago_v_int8.onnx` と同一演算子集合、`Gather` のみ `12`）
- Initializer dtype 内訳: `FLOAT: 168`, `INT64: 16`, `INT8: 134`, `INT32: 36`

### 3.2 ランタイム実行・数値パリティ・CPU レイテンシ比較

権利クリアな合成日本語ページ画像（`1024x1024` 縦横混在）および合成縦書き・横書き行クロップ（`frames = 4, 8, 16, 32`）に対し、同一入力テンソルで Python `onnxruntime`（基準）、Rust `tract-onnx 0.23.11`、Rust `ort 2.0.0-rc.15` を計測した。

#### Koume (`koume_int8_light.onnx`, `[1, 3, 1024, 1024] + valid`)

| ランタイム | 構成 / スレッド | 最適化・ロード時間 | 推論中央値 (ms) | `text_logits` 最大絶対誤差 (vs PyORT) | 2 値マスク (`logit > 0`) 一致率 |
|---|---|---:|---:|---:|---:|
| Python `onnxruntime 1.25.1` | `text_logits` のみ, 1T | — | 754.3 ms | 0.000000 (基準) | 100.0000% |
| Python `onnxruntime 1.25.1` | `text_logits` のみ, 4T | — | 344.2 ms | 0.000000 | 100.0000% |
| Rust `tract-onnx 0.23.11` | 全出力 (`970` nodes) | 339.3–630.1 ms | 1,686.5–1,776.9 ms | 0.2126 | **99.9998%** |
| Rust `tract-onnx 0.23.11` | `text_logits` のみ (`941` nodes) | 353.4–620.2 ms | 1,970.4–2,548.3 ms | 0.2126 | **99.9998%** |
| Rust `ort 2.0.0-rc.15` | 全 4 出力 (`session.run`), 1T | 127.4 ms | 1,505.6 ms | 0.000000 | **100.0000%** |
| Rust `ort 2.0.0-rc.15` | 全 4 出力 (`session.run`), 4T | 81.8 ms | 500.7 ms | 0.000000 | **100.0000%** |

- 注記 1: Rust `ort` スパイクの `session.run` は 4 出力すべてを評価したため Python ORT（`text_logits` のみ要求）より約 1.5〜2 倍遅くなった。PBI-006 では `ort` バックエンドも `text_logits` のみを要求する実行経路を採用する。
- 注記 2: `tract-onnx` の `select_output_outlets(&[output_outlets()[2]])` は 29 ノード（Koruri 用補助ヘッド末尾）を刈り込み、`lem`（16 MB）等の不要な出力確保を避けられる。

#### Kibinago 縦書き (`kibinago_v_int8.onnx`, `batch = 1`, `frames = 4, 8, 16, 32`)

| ランタイム・戦略 | `frames=4` | `frames=8` | `frames=16` | `frames=32` | `argmax` 一致率 (vs PyORT) | CTC 出力 CER 差分 (vs PyORT) |
|---|---:|---:|---:|---:|---:|---:|
| Python `onnxruntime` (1T) | 0.7 ms | 1.2 ms | 2.3 ms | 4.1 ms | 基準 | 0.00pt |
| Rust `ort` (`load-dynamic`, 1T) | 0.87 ms | 1.57 ms | 2.90 ms | 5.59 ms | **100.0%** (`diff=0.0000`) | **0.00pt** |
| Rust `tract` シンボリック単一プラン (`opt=274–500ms`) | 6.31 ms | 6.72 ms | 15.48 ms | 24.79 ms | **100.0%** | **0.00pt** |
| Rust `tract` 具体化バケット `set_symbols` (`opt=25–30ms`) | 1.76 ms | 3.60 ms | 6.26 ms | 11.20 ms | **100.0%** | **0.00pt** |

#### Kibinago 横書き (`kibinago_h_int8.onnx`, `batch = 1`, `frames = 4, 8, 16, 32`)

| ランタイム・戦略 | `frames=4` | `frames=8` | `frames=16` | `frames=32` | `argmax` 一致率 (vs PyORT) | CTC 出力 CER 差分 (vs PyORT) |
|---|---:|---:|---:|---:|---:|---:|
| Python `onnxruntime` (1T) | 0.7 ms | 1.2 ms | 2.3 ms | 4.3 ms | 基準 | 0.00pt |
| Rust `ort` (`load-dynamic`, 1T) | 0.72 ms | 1.42 ms | 2.60 ms | 5.05 ms | **100.0%** (`diff=0.0000`) | **0.00pt** |
| Rust `tract` シンボリック単一プラン (`opt=364–669ms`) | 6.52 ms | 11.01 ms | 11.26 ms | 20.89 ms | **100.0%** | **0.00pt** |
| Rust `tract` 具体化バケット `set_symbols` (`opt=25–29ms`) | 1.77 ms | 3.16 ms | 4.87 ms | 8.62 ms | **100.0%** | **0.00pt** |

- `tract` の `max_abs_diff` は `kib_v` で `0.0000`（`frames=4, 8, 16`）〜 `2.6551`（`frames=32`）、`kib_h` で `1.7799–2.0162` だった。QDQ の丸め境界による 1 量子化ステップ差に起因するとみられるが、全フレームで `argmax` 一致率 **100.0%**、CTC 出力文字列は Python `onnxruntime` と完全一致（CER 差分 **0.00pt**）した。
- `tract` シンボリック単一プランは `batch = 2`（複数行バッチ推論）でもエラーなく出力形状 `[2, 8, 8708]` を返すことを実モデル統合テスト（`tests/runtime_spike.rs`）で確認した。

#### ピークメモリ使用量（macOS `/usr/bin/time -l`）

| ランタイム（全 3 モデル読込・実行） | Max RSS | Peak Memory Footprint |
|---|---:|---:|
| Rust `tract-onnx 0.23.11` | **292.9 MB** (`279.4 MiB`) | **278.0 MB** (`265.1 MiB`) |
| Rust `ort 2.0.0-rc.15` (`load-dynamic`) | 588.2 MB (`561.0 MiB`) | 568.3 MB (`542.0 MiB`) |

## 4. 決定（設計書セクション 3.2 分岐判断）

設計書セクション 6.2 のスパイク合格基準をすべて満たしたため、**分岐 1（目標構成）を採用**する。

1. **既定バックエンド: `default = ["tract"]`（純 Rust `tract-onnx 0.23`）**
   - 3 モデルすべて未対応演算子エラーなしで完走。
   - Python `onnxruntime` 比の `kibinago` `argmax` 一致率 **100.0%**（CER 差分 **0.00pt <= 0.2pt**）、`koume` 2 値マスク一致率 **99.9998%**。
   - ピーク RSS `292.9 MB` で軽量、C/C++・共有ライブラリ依存ゼロ。
   - 1 頁 CPU 処理時間（検出 1 回約 1.7s + 20〜30 行認識約 0.1〜0.3s ≈ 約 2s）は純 Rust 構成として実用的。
2. **任意高速バックエンド: `feature = "ort"`（`ort 2.0.0-rc.15`, `default-features = false, features = ["std", "load-dynamic", "api-24"]`）**
   - `load-dynamic` を既定 feature とすることで、オフライン環境・CI での `cargo check --features ort` 時に C++ バイナリの自動ダウンロードが走らない。
   - 実行速度最優先の環境（4T で `koume` ~344ms + `kibinago` ~1–5ms/行）では `ORT_DYLIB_PATH` または呼び出し側の feature 統合により ONNX Runtime を選択できる。
3. **MSRV の更新**
   - `tract-onnx 0.23`（MSRV `1.91`）および `ort 2.0.0-rc.15`（MSRV `1.92`）採用に伴い、`Cargo.toml` の `rust-version` を `1.77` から `1.92` へ引き上げる。

## 5. PBI-006（バックエンド本実装）への確定パターン

- **`tract` 検出器 (`koume`)**:
  - `set_input_fact(0, f32::fact([1, 3, 1024, 1024]).into())` と `set_input_fact(1, bool::fact([1, 1024, 1024]).into())` を指定する。
  - `let tl = model.output_outlets()?[2]; model.select_output_outlets(&[tl])?;` で `text_logits` のみを選択し、`into_optimized()?.into_runnable()?` を 1 回だけ生成して使い回す。
  - 出力読み出しは `outputs[0].to_plain_array_view::<f32>()?` を使用する（`tract 0.23` API）。
- **`tract` 認識器 (`kibinago_v` / `kibinago_h`)**:
  - **重要**: モデル既存のシンボリック軸名（`batch`, `length`）を上書きする `set_input_fact` を呼ぶと `Impossible to unify Sym(batch)` で失敗する。
  - `into_typed()?.into_decluttered()?` のベース `TypedModel` を保持しつつ、ネイティブシンボリック単一プラン（未キャッシュ形状の即時フォールバック用、最適化 1 回のみ）と、頻出 `(batch, frames)` 向け `TypedModel::set_symbols` 具体化プランの有界キャッシュ（`opt ~25–30ms`、推論 1.5〜3.7 倍高速）を組み合わせる設計を推奨する。
- **`ort` バックエンド**:
  - `ort::init_from(path)`（`ORT_DYLIB_PATH` 指定時）または `ort::init()` で `Environment` を構築し、`Session::builder(&env)?.with_intra_threads(...)` を使用する。
  - `koume` は不要な `lem` / `page_tokens` / `image_logits` の計算を避けるため、`text_logits` のみを出力要求する実行パスを使用する。

## 6. 再現手順

```sh
# 1. git 管理外の ./orono-tiny-models/ に公式 4 ファイルを取得
mkdir -p orono-tiny-models
for f in koume_int8_light.onnx kibinago_v_int8.onnx kibinago_h_int8.onnx vocab.json; do
  curl -fSL "https://huggingface.co/Mori-kamiyama/orono-tiny/resolve/main/$f" -o "orono-tiny-models/$f"
done

# 2. 実モデル契約テスト（tract）
ORONO_MODELS_DIR=./orono-tiny-models cargo test --release --test runtime_spike -- --ignored

# 3. スパイクベンチマーク（tract 単体）
ORONO_MODELS_DIR=./orono-tiny-models cargo run --release --example runtime_spike

# 4. スパイクベンチマーク（ort 併用、要 libonnxruntime 共有ライブラリ）
ORONO_MODELS_DIR=./orono-tiny-models ORT_DYLIB_PATH=/path/to/libonnxruntime.dylib \
  cargo run --release --no-default-features --features ort --example runtime_spike
```
