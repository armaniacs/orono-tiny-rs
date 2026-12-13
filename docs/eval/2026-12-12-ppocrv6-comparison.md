# Orono Tiny 評価・PP-OCRv6 比較レポート

- 実施日: 2026-12-12
- 対象クレート: `orono-tiny` `0.1.0`（`tract` / `ort`）
- 対象設計書: [設計書セクション 7](../superpowers/specs/2026-12-12-orono-tiny-rs-design.md)
- プライバシー方針: 本レポートには実スキャン画像や個別ページの生本文を含めず、匿名化した数値指標および再現手順のみを記録する（`eval_bench` は既定で `--redact-text` 有効）。

---

## 1. 再現手順（合成データセット + ローカル実スキャン比較）

### 1.1 権利クリアな合成 5 分類データセットの生成

`eval-local/` は `.gitignore` 対象であり、生成画像・レポートはリポジトリに混入しない。

```sh
python3 scripts/generate_synthetic_eval.py --output-dir eval-local/synthetic
```

生成される 5 カテゴリ（各 2 頁、計 10 頁、`1200x1600` PNG + `.txt` 正解テキスト）:

1. `vertical_single`: 縦書き単段（6 行/頁）
2. `vertical_two_col`: 縦書き二段組（上段 5 行 + 下段 5 行、段間余白あり）
3. `horizontal`: 横書き見出し・本文・英数字・記号混在（7 行/頁）
4. `mixed`: 横書き見出し 2 行 + 縦書き本文 5 行の混在（7 行/頁）
5. `vertical_ruby`: 縦書き本文 4 行 + 右側ルビ（ふりがな、本文 44px に対し 19px、各頁 13 箇所）。`.txt` 正解は本文のみを格納し、ルビ混入による見かけ CER 変化と本文破壊の有無を分離観察する。

### 1.2 `--release` ビルドでの `orono-tiny` 計測

速度計測は必ず `--release` で実行する（デバッグビルドでは `eval_bench` が警告を表示し、純 Rust 画像処理・`tract` が 10 倍以上遅く出る）。

```sh
# 既定の純 Rust (`tract`)
cargo run --release --example eval_bench -- \
  --dataset-dir eval-local/synthetic \
  --models-dir orono-tiny-models \
  --runtime tract \
  --warmup 1 --runs 2 --require-ground-truth \
  --output-json eval-local/report_tract.json \
  --output-md eval-local/report_tract.md

# 任意 ONNX Runtime (`ort`, 動的ロード・4 スレッド)
ORT_DYLIB_PATH=/path/to/libonnxruntime.dylib \
cargo run --release --features ort --example eval_bench -- \
  --dataset-dir eval-local/synthetic \
  --models-dir orono-tiny-models \
  --runtime ort --threads 4 \
  --warmup 1 --runs 2 --require-ground-truth \
  --output-json eval-local/report_ort_t4.json \
  --output-md eval-local/report_ort_t4.md
```

### 1.3 ローカル実スキャン画像での PP-OCRv6（`pdfukei`）比較手順

私物スキャン画像や個人データを含む評価は、必ずリポジトリ外パス（例: `~/eval-scans/`）または `.gitignore` 配下の `eval-local/real-scans/` に配置する。公正比較のため、以下を揃える。

1. **読み順整序の統一**: `orono-tiny` 本体は生の行集合（`Vec<TextLine>`）のみを返すため、`pdfukei` 側の PP-OCRv6 と全文 CER を比較するときは、**両エンジンとも `pdfukei` の共通読み順整序を通した全文**で比較する（あるいは行対応 CER で比較する）。
2. **計測条件の統一**: `--release` ビルド、同一マシン・同一スレッド数、ウォームアップ 1 回以上、各頁複数回実行の中央値・p95。
3. **ベースライン JSON の作成**: `pdfukei` 側で同データセットを計測した集計サマリを `eval-local/ppocrv6_baseline.json` として保存する。

```json
{
  "engine_name": "PP-OCRv6 (pdfukei / pure-onnx-ocr)",
  "name": "PP-OCRv6 (pdfukei / pure-onnx-ocr)",
  "vertical_cer": 0.2500,
  "horizontal_cer": 0.0200,
  "median_ms": 1800.0,
  "median_ms_per_page": 1800.0
}
```

> 実装注: `eval_bench` のローダ（`examples/eval_bench/metrics.rs::load_baseline_json`）が読むキーは `engine_name`・`vertical_cer`・`horizontal_cer`・`median_ms` である。旧例の `name`・`median_ms_per_page` のみだと速度判定が無警告で `PENDING` になるため、両表記を併記する。

4. **合格基準の自動判定**: `--baseline-json` を渡すと設計書セクション 7.2 の Pass/Fail 判定表が自動出力され、既定の `--redact-text` により個別本文は一切レポートへ書き出されない。

```sh
cargo run --release --example eval_bench -- \
  --dataset-dir eval-local/real-scans \
  --models-dir orono-tiny-models \
  --runtime tract --warmup 1 --runs 3 \
  --baseline-json eval-local/ppocrv6_baseline.json \
  --output-json eval-local/real_report_tract.json \
  --output-md eval-local/real_report_tract.md
```

---

## 2. 合成 5 分類データセット実測結果（`--release`）

### 2.1 計測環境・モデル整合性

- ホスト: macOS (`aarch64`, Apple M1 8 コア)
- Rust: `--release` ビルド
- 計測条件: `--warmup 1 --runs 2`（各頁 2 回計測の中央値、空白・改行無視 CER）
- 使用フォント: `/System/Library/Fonts/ヒラギノ明朝 ProN.ttc`
- 必須 4 ファイル合計サイズ: **21,961,984 B（約 21.96 MB）**
  - `koume_int8_light.onnx`: `a4ff316e1589d714961e9cab3c95c884ecc2a5765f5fad72c517ceaf92b6750e`
  - `kibinago_v_int8.onnx`: `fbfe4b4e2830350772d9c169083cddb530f8343672651c5fde6d7fea45d0ef94`
  - `kibinago_h_int8.onnx`: `f64c19aed6794bbdde06f903adea7f34d7ea82177d957d68275e6237f7ae7cb6`
  - `vocab.json`: `14e1a00790f8665b46f05ed118340a22baa266490b63f48f75a1d9f311c4815e`

### 2.2 全体サマリ（`tract` vs `ort` 4 スレッド）

| ランタイム | 初回ロード (ms) | 非ルビ 4 分類平均 CER (8 頁) | 全 5 分類平均 CER (10 頁, ルビ無フィルタ) | 1 頁中央値 (ms) | 1 頁 p95 (ms) |
|---|---:|---:|---:|---:|---:|
| `tract` (既定・純 Rust) | 1169.5 | **0.40%** | 13.83% | 2356.2 | 2449.0 |
| `ort` (`load-dynamic`, 4T, ORT 1.25.1) | 262.7 | **0.40%** | 13.83% | **675.6** | **832.0** |

- **`tract` vs `ort` 精度パリティ**: 全 10 頁すべてでページ別 CER が小数第 2 位まで完全一致（差分 **0.00pt**、`<= 0.2pt` 基準を満たす）。
- **速度比**: `ort`（4 スレッド）は `tract` の **約 3.49 倍高速**（中央値 675.6 ms vs 2356.2 ms）。いずれのランタイムでも処理時間の約 83〜85% は Koume 行検出段（`1024x1024` 入力）が占める。

### 2.3 カテゴリ別実測値

#### `tract`（既定・純 Rust、`--release`）

| カテゴリ | 頁数 | 平均 CER | 中央値 (ms) | p95 (ms) | 検出中央値 (ms) | 認識中央値 (ms) | 検出総行数 |
|---|---:|---:|---:|---:|---:|---:|---:|
| `horizontal` | 2 | 0.00% | 2360.1 | 2363.9 | 2010.7 | 349.4 | 14 (縦0/横14) |
| `mixed` | 2 | 0.41% | 2386.6 | 2449.0 | 2048.1 | 338.5 | 14 (縦10/横4) |
| `vertical_single` | 2 | 0.84% | 2296.4 | 2305.0 | 2012.2 | 284.3 | 12 (縦12/横0) |
| `vertical_two_col` | 2 | 0.34% | 2357.3 | 2389.2 | 2007.8 | 349.5 | 20 (縦20/横0) |
| `vertical_ruby` | 2 | 67.57% | 2377.8 | 2399.4 | 2014.9 | 362.8 | 32 (縦32/横0) |

#### `ort`（`load-dynamic`、4 スレッド、`--release`）

| カテゴリ | 頁数 | 平均 CER | 中央値 (ms) | p95 (ms) | 検出中央値 (ms) | 認識中央値 (ms) | 検出総行数 |
|---|---:|---:|---:|---:|---:|---:|---:|
| `horizontal` | 2 | 0.00% | 671.3 | 685.1 | 548.9 | 122.5 | 14 (縦0/横14) |
| `mixed` | 2 | 0.41% | 730.5 | 832.0 | 614.8 | 115.7 | 14 (縦10/横4) |
| `vertical_single` | 2 | 0.84% | 666.8 | 698.9 | 580.4 | 86.4 | 12 (縦12/横0) |
| `vertical_two_col` | 2 | 0.34% | 678.4 | 687.4 | 573.6 | 104.8 | 20 (縦20/横0) |
| `vertical_ruby` | 2 | 67.57% | 660.4 | 681.9 | 567.0 | 93.5 | 32 (縦32/横0) |

---

## 3. ルビ・段組み挙動の観察所見

### 3.1 ルビ（ふりがな）付き縦書きの挙動（`vertical_ruby` 実測）

- **試験条件**: 本文 44px（各頁 4 行、計 8 行）に対し、右側に 19px（本文の約 43% 幅）のルビを計 26 箇所（各頁 13 箇所）配置。
- **本文の保全**: 全 8 行の本文行は 1 行も欠落・破壊されず、**本文行単体では 8/8 行すべて完全一致（誤読 0 文字）** で認識された。
- **ルビの独立行検出**: 全 26 箇所のルビのうち **24 箇所（各頁 12/13 箇所、92.3%）が独立した細い縦書き行（`Orientation::Vertical`）として検出・認識** された（省略された 2 箇所はいずれも 2 文字の短いルビ）。
- **見かけ CER への影響**: ルビ行を無フィルタのまま本文のみの正解テキストと比較すると、ルビ文字列が挿入誤差として計上されるため、ページ全体 CER は 67.57%（`page_01` 64.86%、`page_02` 70.27%）へ跳ね上がる。
- **`pdfukei` 連携での実務対策**: `TextLine.quad` には元画像座標系の正確な 4 頂点が入るため、呼び出し側（`pdfukei`）の後処理で「ページ内の中央行幅に対する短辺比が一定未満（例: `< 0.6`）かつ本文行の右側に近接する短い縦書き行」をルビ候補として除外または別タグ化できる。なお、実スキャン書籍（かすれ・低解像度・極小 6pt 級ルビ）での検出傾向はローカル実スキャン評価で追加確認が必要である。

### 3.2 二段組の段間余白感度（`vertical_two_col` 観察）

- 初期試作で上下段の余白が約 1 文字分（約 46px）しかなかった場合、Koume の PSE は上下段の行を 1 本の長い縦書き行へ連結した。
- 段間余白を一般的な二段組水準（約 200px）とした結果、上下段とも 10/10 行が独立して検出され、CER は **0.34%**（`page_01` 0.00%、`page_02` 0.68%）となった。段間が非常に狭い組版（新聞の極狭段間等）では実スキャンでの確認が望ましい。

### 3.3 図表・劣化スキャン

- 権利クリアな合成ページには写真・複雑な罫線表・裏写り・強傾斜劣化は含まれないため、図表誤検出件数と劣化耐性はローカル実スキャン評価で測定する。

---

## 4. 設計書セクション 7.2 合格基準に対する判定表

事実と未検証項目を厳格に区別して記録する。

| 評価層 | 項目 | 合格基準 | 実測値 / 観察結果 | 判定 |
|---|---|---|---|---|
| 層 1: パリティ | `tract` vs `ort` 認識 CER 差 | `<= 0.2pt` | 合成 10 頁で **0.00pt** 差（ADR 0001 の Python `onnxruntime` 単頁比較でも argmax 100% 一致） | **PASS** |
| 資源制約 | モデル合計サイズ | `< 30 MB` | 必須 4 ファイル合計 **21.96 MB**（21,961,984 B） | **PASS** |
| 層 2: ルビ耐性 | 本文破壊の有無・傾向記録 | 本文読解を破壊する致命的誤検出がないこと（軽微傾向は課題記録） | 合成 `vertical_ruby` で本文 8/8 行は完全一致（本文破壊なし）。一方、ルビの 92.3% が独立行として検出されるため呼び出し側での行幅フィルタ方針を記録。実スキャン書籍ルビ・図表はローカル追加確認要 | **CONDITIONAL (合成確認済み / 実スキャン要確認)** |
| 層 2: 縦書き精度 | 対 PP-OCRv6（`pdfukei`）全文 CER | PP-OCRv6 より改善（CER 低下） | `orono-tiny` 合成縦書き単段 0.84%・二段組 0.34%。本リポジトリ環境に PP-OCRv6 実行バイナリと私物実スキャンが存在しないため、ローカル環境で `--baseline-json` を指定して最終比較する | **PENDING (ローカル PP-OCRv6 比較待ち)** |
| 層 2: 横書き精度 | 対 PP-OCRv6（`pdfukei`）全文 CER | 悪化 `<= +1.0pt` 以内 | `orono-tiny` 合成横書き 0.00%。ローカル PP-OCRv6 ベースライン比較待ち | **PENDING (ローカル PP-OCRv6 比較待ち)** |
| 層 2: CPU 速度 | 対 PP-OCRv6（`pdfukei`）中央値 ms/page | PP-OCRv6 同等以上（目標 1.5〜2 倍） | `orono-tiny`（Apple M1 `--release`）: `tract` 2356.2 ms/page、`ort` (4T) 675.6 ms/page。ローカル PP-OCRv6 同条件計測との対比待ち | **PENDING (ローカル PP-OCRv6 比較待ち)** |

---

## 5. 実スキャン追補（私物スキャン PDF、GT なし、2026-12-12 実施）

- 対象: 見開き混在の国語スキャン PDF 9 頁（`pdfukei` 既定分割で 16 単頁：`split` 7 見開き→14 頁＋`keep` 2 頁、RTL）。`eval_bench` 入力は pymupdf で 184dpi 相当（pdfukei ラスタライズと同倍率 2.56x）に描画し、分割頁は中央で左右半分に切断（RTL：右半分→左半分の順）して `eval-local/real-scans/kokugo/page_01..16.png` に配置（`.gitignore` 対象、本文の転記 GT は作成していない）。
- ベースライン: `pdfukei 0.9.3 --ocr --ocr-model medium --dry-run --format json`（既定分割）で warmup 1＋本計測 3 回 → `eval-local/ppocrv6_baseline_kokugo.json`（`median_ms` のみ、`vertical_cer`/`horizontal_cer` は `null` のため精度判定は PENDING のまま）。
- `orono-tiny` 側: `cargo run --release --example eval_bench -- --dataset-dir eval-local/real-scans/kokugo --runtime tract --warmup 1 --runs 3 --baseline-json eval-local/ppocrv6_baseline_kokugo.json` → `eval-local/kokugo_report_tract.{json,md}`（既定 `--redact-text`）。

| 項目 | `orono-tiny` (`tract`) | PP-OCRv6 (`medium` 実測) | 判定 |
|---|---|---|---|
| 速度中央値 | 2156.3 ms/page（p95 2862.8 ms、検出 1275.6 ms＋認識 850.4 ms、初回ロード 739.2 ms） | 3216.0 ms/page（CLI wall/16 の中央値、ラスタライズ＋モデルロード償却込み） | **PASS (1.49x)**（計測定義が異なる点に注意） |
| 検出総行数 | 290 行（16 頁） | 360 行（16 頁） | 参考値（GT なしでは過不足判定不可） |
| 縦書き/横書き精度 | CER は GT なしのため N/A | 同左 | **PENDING (GT 転記待ち)** |

- エンジン間乖離（GT ではなく相対乖離 `2*lev/(lenA+lenB)`、本文は非出力・数値のみ）: 16 頁平均 22.3%。頁 `page_07`〜`page_14`（本文頁）は 3.1〜13.0% と概ね一致し、文字数もほぼ同等（例: `page_07` orono 599 ch vs PP-OCRv6 592 ch）。乖離が大きいのは疎な頁（`page_06` 45.3%・約27 ch、`page_15` 73.7%・約30〜50 ch、解答用紙グリッド `page_16` 78.9%・約80〜110 ch、両エンジンとも断片化）と同行数頁の認識差（`page_01` 42.1%、31 行/31 行・約290 ch）であり、真の優劣は GT 転記後の CER 比較が必要。
- 注意: 合成代理比較（§2／旧 §4 機器値）で観測した「全文 CER への読み順整序の影響」は実スキャンでも同様に成立し得る。GT 転記後は §1.3.1 の共通読み順整序を通した全文比較（または行対応 CER）で再判定すること。

---

## 6. PBI-16 内部並列化の付加測定（2026-12-13 実施）

公開 API・`OronoConfig`・既定 feature を変更せず、検出の letterbox/正規化・領域ごとの座標変換、認識の rectify・`tract` 推論バッチ・CTC デコードを標準ライブラリの scoped threads で並列化した。ワーカー数は `available_parallelism` を最大 4 で制限し、入力順を復元してから出力する。

| 対象 | 変更前 | 変更後 | 差分 |
|---|---:|---:|---:|
| 20 行縦書き頁の認識中央値 | 877.4 ms | 511.1 ms | -41.8% |
| 同頁の合計中央値 | 5368.6 ms | 3944.3 ms | -26.5% |
| 合成 10 頁の頁別 CER | 13.83%（全体平均） | 13.83%（全体平均） | 0.00pt |

- 条件: Apple M1、`--release`、`--warmup 1 --runs 3`。20 行頁は本計測用に合成した fixture で、検出 20 行を確認した。CER は並列化による精度目標ではなく、変更前後の等価性確認用である。
- 20 行頁の速度比較はシステム負荷の変動を含むため、数値は参考値である。変更後の合成 10 頁全体のレイテンシは異常に大きくなっており、外部負荷の影響を排除した絶対速度比較には使用しない。CER は全ページで一致している。
- 等価性テスト: 縦横混在・行順・`max_batch_size=1`・空行/rectify 不能・letterbox の全分岐・並列結果順序・ワーカーパニックの `OronoError` 伝播。`cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test`（93 passed）/ `cargo check --no-default-features` 通過。

---

## 7. PBI-17 フレームバケット統合の付加測定（2026-12-13 実施）

認識器入力を内部的な 8 フレーム単位のバケットに切り上げ、近い行長の Crop を白（`0.0`）で長軸方向にパディングして同一バッチへまとめた。CTC デコードは各行の元フレーム数までに制限するため、バケット padding が文字を追加しない。同じフレーム長だけのグループは PBI-16 の並列分割を維持し、複数の元フレーム長を含む小グループは 1 バッチにまとめる。

| 対象 | 変更前 | 変更後 | 差分 |
|---|---:|---:|---:|
| 合成 10 頁の頁別 CER | 13.83%（全体平均） | 13.83%（全体平均） | 0.00pt |
| 合成 10 頁の認識中央値 | 113.4 ms | 79.2 ms | -30.2% |
| 合成 10 頁の合計中央値 | 1883.2 ms | 1374.6 ms | -27.0% |

- 条件: Apple M1、`--release`、`--warmup 1 --runs 3`。CER は全 10 頁で完全一致。速度はシステム負荷の変動を含む参考値である。
- 自動テスト: フレーム→バケット境界（0・1・8・9・16・17・25）、縦横両方向の padding 内容、近い行長の 1 バッチ化、`max_batch_size=1`、元フレーム prefix を超える文字が出力されないこと、並列結果順序。`cargo test` 97 passed。
- 行単位一致（2026-12-13 追記・PBI-25）: 実モデルで同一頁をバケットあり／正確フレーム長（`Grouping::Exact`）の 2 モードで認識し、行数・行順・書字方向・各行テキストを比較した。合成 10 頁・計 92 行で **テキスト不一致 0 行**。confidence は最大 `3.84e-2` の差が出た（例: `0.8952` vs `0.9337`）。入力幅が変わると境界の文脈と `tract` の形状別カーネル選択が変わるため、確率値の完全一致は原理的に得られない。テストはテキスト完全一致を等価性の主判定とし、confidence は総崩れ検出用に差 `5e-2` を上限として表明する。
- 行単位一致テストの実行方法: `ORONO_E2E_PAGE=eval-local/synthetic/mixed/page_01.png cargo test --release --lib -- --ignored --nocapture real_model_bucket`（公式 ONNX を `ORONO_MODELS_DIR`、既定 `./orono-tiny-models` に配置）。

---

## 8. PBI-18 ホットループのコピー排除（2026-12-13 実施）

`tract` バックエンドの検出・認識入力について、`slice -> Vec -> ndarray -> Tensor` の経路を `Tensor::from_shape(slice)` の直接コピーへ置き換えた。連続な出力は `iter().copied().collect()` ではなく `as_slice().to_vec()` で一括コピーする。公開 API・`OronoConfig`・モデル演算は変更していない。

| 対象 | 変更前 | 変更後 | 差分 |
|---|---:|---:|---:|
| ピークRSS（10 頁連続） | 522,076,160 B | 516,849,664 B | -5,226,496 B（約 -1.0%） |
| ピークメモリ footprint | 511,607,648 B | 506,479,432 B | -5,128,216 B |
| 合計中央値（交互 A/B の各3回の中央値） | 1667.8 ms | 1645.2 ms | -1.4% |
| 認識中央値（同 A/B） | 100.2 ms | 93.8 ms | -6.4% |
| 合成 10 頁の頁別 CER | 13.83%（全体平均） | 13.83%（全体平均） | 0.00pt |

- 条件: Apple M1、`--release`、`--warmup 1 --runs 3`。速度は変更前/後バイナリを交互に実行して系統負荷の差を抑えた。RSS は `/usr/bin/time -l` の単発値で、割当て戦略の違いにより差は小さい。
- 自動テスト: `Tensor::from_shape` が従来の `Array4`/`Array3 -> Tensor` 変換とバイト単位で一致すること、実モデルの ONNX Runtime 参照テスト、合成 10 頁の CER 一致。`cargo test` 98 passed、`cargo check --features ort` 通過。

---

## 9. PBI-19 CTCデコード高速化の付加測定（2026-12-13 実施）

CTC の softmax 分母計算を `f64::exp` から `f32::exp` へ変更し、確率の累積は引き続き `f64` で行う。文字列・CTC collapsing・公開 API は変更していない。

| 対象 | 変更前 | 変更後 | 差分 |
|---|---:|---:|---:|
| 200 ステップのデコード（同一バイナリ内 A/B 3 回の中央値） | 7.33 ms/decode | 5.71 ms/decode | 約 -22% |
| 実モデル合成 10 頁の文字列 | 92 行 | 92 行 | 全行一致 |
| 実モデル合成 10 頁の信頼度最大差分 | - | `5.960464477539063e-08` | `<= 1e-6` |
| 合成 10 頁の頁別 CER | 13.83%（全体平均） | 13.83%（全体平均） | 0.00pt |

- マイクロベンチは `cargo test --release --lib recognize::ctc::tests::bench_decode -- --ignored --nocapture`。参照実装と最適化実装を同一プロセスで交互に 20 回ずつ実行し、3 回の中央値を採用した。
- 自動テスト: ランダム logits（1・2・17・200 ステップ）と極端 logits（`1e30`・`±Infinity`）で、参照実装と文字列が完全一致し信頼度差が `1e-6` 以内であることを確認。`cargo test` 99 passed、`cargo check --features ort` 通過。

---

## 10. PBI-21 認識器ピークメモリの実測と推定式（2026-12-13 実施）

認識器の同時実行でピークメモリがどう決まるかを実測し、推定式を記録する。**コードの挙動は変更していない**（測定のための一時変更はコミットしていない）。

### 10.1 推定式

- 1 バッチ分の logits: `batch × steps × VOCAB_SIZE × 4 B`（`VOCAB_SIZE = 8708`、`steps = frames`。バケット化後は `frames` が 8 の倍数のバケット幅になる）。
- 1 頁分の logits 保持量: `Σ_batches batch × steps × 8708 × 4 B`。すべてのバッチ出力は復号を始める前に `Vec` へ揃うため、**この保持量は並列度に依存しない**。
- 同時実行に伴う一時作業メモリ: 認識器の並列度は最大 4（`default_worker_count()`）で、`tract` の中間活性は `batch × frames` に比例する。したがってピーク RSS は `並列度 ×（1 呼び出し分の作業メモリ）` の影響を受ける。
- 以上より `並列度 × max_batch_size × steps × VOCAB_SIZE × 4 B` は logits 部分の**目安**であり、実際のピークに対する**下限の見積り**でしかない。

### 10.2 測定条件

- ホスト: Apple M1（8 コア）、macOS、`--release`、`tract`、`max_batch_size=32`（既定）、`--warmup 1 --runs 3`、各条件 10 頁。
- 合成頁: 横書き 7 文字・30 px の行を 48 px 間隔で配置（[再現用生成器](../../examples/eval_bench/generate_long_lines.py)）。全行がバケット 32 フレーム（`bucket_frames=32`、`steps=32`）に揃うことを一時計測（未コミット）で確認した。行数は 1 行（基準）/ 32 行 / 127 行（4 列 × 32 行を描画し、検出器の出力は 127 行）。
- 並列度: 既定の 4 と、測定専用ビルドで `recognizer_parallelism()` を `1` に固定したもの（未コミット）。両バイナリを交互に実行し、`/usr/bin/time -l` の `maximum resident set size` の 3 回の中央値を採用した。
- 注意: 並列度はバッチ分割にも影響する。32 行頁は並列度 4 で 8 行 × 4 バッチ、並列度 1 で 32 行 × 1 バッチになる。127 行頁は並列度 4 で 32 行 × 4 バッチを同時実行、並列度 1 で同じ 4 バッチを順次実行する。

### 10.3 実測値（ピーク RSS の中央値、バイト）

| 行数/頁 | 並列度 | ピーク RSS | logits 保持量（推定） | 1 行頁からの増分 |
|---:|---:|---:|---:|---:|
| 1 | 4 | 309,444,608 | 1,114,624 | - |
| 1 | 1 | 309,133,312 | 1,114,624 | - |
| 32 | 4 | 451,149,824 | 35,667,968 | 141,705,216 |
| 32 | 1 | 536,428,544 | 35,667,968 | 227,295,232 |
| 127 | 4 | 1,180,368,896 | 141,568,768 | 870,924,288 |
| 127 | 1 | 595,673,088 | 141,568,768 | 286,539,776 |

### 10.4 考察

- **logits 推定は実測の増分に包含される**: 推定値は増分の約 16〜49% で、常に実測より小さい。式は下限として正しいが、実際のピークを決めるのは主に `tract` の作業メモリである。
- **並列度の効果は一様でない**: 127 行頁では並列度 4 が直列の約 2 倍（+584,695,808 B）だが、32 行頁では並列度 4 の方が小さい（-85,278,720 B）。後者では 1 バッチが 32 行から 8 行へ小さくなる効果が同時実行のコストを上回ったと解釈できる（要因の切り分けは推測）。
- したがって「logits が `workers` 倍に常駐する」という単純な乗算は正確ではない。正確には (a) logits は頁内の全バッチ分が復号前に保持され並列度に依存しない、(b) `tract` の作業メモリが同時実行数に応じて増える、の 2 点である。
- `max_batch_size` を上げると 1 バッチが大きくなり、並列度が高いほど同時作業メモリも増える。頁の行数と `max_batch_size × 並列度` を合わせて見積もる必要がある。
- 数値は負荷・アロケータ・OS により変動する**参考値**である。

### 10.5 再現手順

```sh
# 1) 合成頁（eval-local/ は .gitignore 対象）
python3 examples/eval_bench/generate_long_lines.py \
  --output-dir eval-local/long_lines/set --pages 10 \
  --lines 32 --chars 7 --font-size 30 --spacing 48

# 127 行頁（4 列 × 32 行）を再生成する場合
python3 examples/eval_bench/generate_long_lines.py \
  --output-dir eval-local/long_lines/set127_10 --pages 10 \
  --columns 4 --lines 32 --chars 7 --font-size 30 --spacing 48

# 2) 計測（--release、ウォームアップ 1 回＋本計測 3 回）
cargo build --release --example eval_bench
/usr/bin/time -l target/release/examples/eval_bench \
  --dataset-dir eval-local/long_lines/set \
  --models-dir orono-tiny-models --runtime tract --warmup 1 --runs 3

# 3) 並列度 1 と比較する場合は src/backend/tract.rs の
#    recognizer_parallelism() を一時的に 1 にして同様にビルド・計測し、変更を戻す。
```

### 10.6 実装後: PBI-22 の inflight 上限（2026-12-13 実施）

`src/recognize/mod.rs` に 256 MiB の内部予算と作業メモリ係数 6 を導入し、`inflight = min(parallelism, budget / estimated_request_bytes)` で同時実行バッチ数を制限した。係数 6 は §10.4 の実測（入力＋logits の 3.6〜6.4 倍）の保守側。バッチ構成・パディング幅・出力は変更していない。

測定条件は §10.2 と同じ（Apple M1、`--release`、`tract`、`max_batch_size=32`、`--warmup 1 --runs 3`、10 頁）。実装後の並列度は既定の 4。

| 行数/頁 | 実装前 p4 | 実装後 p4（3 回の中央値） | 差 |
|---:|---:|---:|---:|
| 1 | 309,444,608 | 309,362,688 | -81,920 |
| 32 | 451,149,824 | 459,210,752 | +8,060,928 |
| 127 | 1,180,368,896 | 592,297,984 | -588,070,912 |

実装後の生値:

- 1 行: 309,346,304 / 309,362,688 / 309,428,224 B
- 32 行: 463,667,200 / 457,719,808 / 459,210,752 B
- 127 行: 592,297,984 / 591,085,568 / 597,245,952 B

考察:

- 127 行頁は 1 バッチ 32 行 × 32 フレームの推定が約 239 MB となり、256 MiB 予算では `inflight=1` に落ちる。実測は並列度 1 の事前値（595,673,088 B）とほぼ一致し、並列度 4 で増えていた `tract` の同時作業メモリが解消されたと解釈できる。
- 32 行頁は 1 バッチ 8 行 × 32 フレームの推定が約 60 MB のため `inflight=4` のままで、差は測定誤差の範囲（+1.8%）。
- 1 行頁は元々 1 リクエストのみで、変化なし。
- 予算は静的な推定であり、実測のピークを厳密に保証するものではない。`max_batch_size` をさらに上げる場合は §10.1 の式と本節の係数を再確認すること。

