# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.10] - 2027-01-02

No breaking API changes. Internal performance round focused on the detector graph and CTC decoding. Release comparison against v0.2.9 confirmed identical text, line counts, and CER on all 46 evaluated pages (`docs/eval/2027-01-02-release-comparison-0.2.10.md`). Page median fell 9.1% on synthetic, 11.0% on the 32-line set, and 6.1% on the 127-line set; detect median fell 13.2% to 14.3% across datasets, and peak RSS fell 0.5% to 3.5%.

### Changed

- **検出器の expand 活性化を融合**: `MoveAxis(3 -> 1)` + バイアス加算 + ReLU（`blocks.{0,1,2}/expand/expand.2/Relu.low`）を `TransposeBiasRelu` 1 パスに置き換えました。L1 セット競合を避ける 8 行ブロック・16 画素タイルと、16 チャネル単位の executor 並列で処理します。実モデルのロジットはビット一致します。
- **検出器の LayerNorm affine を融合**: local-FFN の `Add(Mul(x, scale), bias)` を `LastAxisAffine` に置き換え、2 回のブロードキャストパスを 1 回にしました（乗算と加算の順序は維持し、ビット一致）。最終軸を NEON で処理します。
- **検出器のマスク選択を融合**: 末尾軸ブロードキャストの `Iff(mask, x, +0.0)` 9 ノードを `WhereScalar` に置き換え、マスクを 1 回読む pass にしました。
- **CTC argmax を NEON 化**: `greedy_decode` の行 argmax を 4 要素単位の厳密比較（同値は先頭列を保持）と整数ビット判定による非有限検出に置き換え、スカラー実装と同じ添字・エラー・値を維持します。
- 検出器プロファイルでは `MoveAxis` 6→3、`OptBinChain(Add+Max)` 3→0、`Iff` 9→0、`Mul`/`Add` の LayerNorm ペア 3+3→0 になりました。`eval_bench` の interleaved A/B では対象 4 データセットでページ中央値 -6.1%〜-11.0%、検出中央値 -13.2%〜-14.3%、ピーク RSS -0.5%〜-3.5% でした。全 46 ページの出力テキスト・行数・CER は一致しています（計測記録: [パフォーマンスラウンド](docs/eval/2027-01-02-perf-round.md)・[リリース比較](docs/eval/2027-01-02-release-comparison-0.2.10.md)）。

## [0.2.9] - 2026-12-30

No breaking API changes. Internal performance and robustness round with a denser-page batching change. Release comparison against v0.2.8 confirmed identical text, line counts, and CER on all 46 evaluated pages (`docs/eval/2026-12-30-release-comparison-0.2.9.md`). On the 127-line long-line set, page median fell from 1102.8 to 565.7 ms (-48.7%), recognizer median from 865.1 to 328.0 ms (-62.1%), and peak RSS from 495.2 to 405.5 MiB (-18.1%).

### Changed

- **密なページの認識バッチを並列実行できるよう分割**: 同一形状グループが 256 MiB の inflight 予算で 1 リクエストに直列化されるときだけ、並列度ぶんのリクエストが予算に収まるようバッチを分割するようにしました。すでに並列実行できているグループと小さい混在長グループは従来のバッチ構成を維持します。127 行頁の計測ではページ中央値 -48.7%、認識中央値 -62.1%、ピーク RSS -18.1% で、全 46 ページの出力が一致しました。
- **CTC デコードの softmax 計算を高速化**: 寄与が `f32` 精度未満の logit 項（最大値との差が -28 未満）を `exp` 計算から除外しました。省略総和の上限は `8708 * exp(-28) < 6.1e-9` で、既存の 4 ULP 許容差テストに加えてカットオフ経路専用のテストで誤差上限を固定しています。
- **行 crop の RGB 双一次サンプリングに内部画素の高速経路を追加**: 4 近傍すべてが画像内にある一般的な画素では境界チェックと行アドレス計算を省略し、外部画素や端では従来経路を使います。従来の全ページグレー変換参照とのビット一致テストは維持しています。
- **行ジオメトリの射影行列計算を 1 回に共有**: 認識パイプラインで検証と warp が別々に行っていた `CropGeometry` 計算を共有し、既定設定での重複求解をなくしました。
- **PSE の `seeded` 配列を廃止**: 訪問済みコア画素をラベル配列の `-1` センチネルで表し、1 MB の `Vec<bool>` を削除しました。`expand_labels` は `-1` を未ラベルと同じく拡張対象として扱い、領域抽出結果は従来と同じです。
- **モデルファイル読み込みの再確保を削減**: `from_dir` が `metadata.len()` を上限内の容量ヒントとして使い、複数 MB のモデル読み込み時の `Vec` 再確保を減らしました。あわせてルビ幾何計算の一時 `Vec` を固定配列にしました。

### Fixed

- **極端な入力寸法での panic を防止**: `expand_detector_logits` の 2 チャネル乗算と `contour_for_label` の歩数上限を checked / saturating 演算にし、letterbox の 0 寸法・0 サイズ入力と `canvas_quad` の空 polygon は panic せずフォールバックまたは `Inference` エラーを返します。
- **欠落 crop の黙殺を防止**: `decode_batch_output` で行の frame 数が欠けている場合に `unwrap_or(0)` で空文字として扱わず、`Inference` エラーとして報告します。
- **download の資産単位上限をダウンロード本文にも適用**: 公式 `vocab.json` の取得が他資産の 64 MiB 上限ではなく自身の 8 MiB 上限で中断されるようにし、`install_part` の既存ファイル検証も同じ上限を使うようにしました。上限超過の `vocab.json` がキャッシュに残り後続ロードが毎回失敗する経路を塞ぎました。

## [0.2.8] - 2026-12-23

No breaking API changes. Internal-only round: page preparation borrows RGB8 inputs, temporary buffers are released earlier, and the largest modules are split by responsibility. Public APIs, normal output, and error order are unchanged. Release comparison against v0.2.7 confirmed identical text, line counts, and CER on all 46 evaluated pages (`docs/eval/2026-12-23-release-comparison-0.2.8.md`).

### Changed

- **ページ準備の RGB バッファを借用**: RGB8 入力はコピーせず `Cow` で借用し、寸法検証を `PageDims` の単一境界に集約しました。最大約 403 MB の複写をなくし、公開 API・出力・エラー順序は不変です（PBI-121）。
- **認識パイプラインのメモリと予算を整理**: pack 済み crop を早期解放し、3 系統に分かれていたバイト数計算を `MemoryModel` に集約、行ジオメトリを 1 回計算して検証と warp で共有しました。`recognize` は budget / plan / tests に分割しています（PBI-122・123・124）。
- **backend の責務を分割**: tract バックエンドを cache / load / rewrite / tests に分け、tract/ort の入力形状とエラー文言を共有し、`BackendOptions` と generic アダプタに整理しました（PBI-117〜120）。
- **テスト fixture を共通化**: 各テストモジュールに複製されていた 8,708 エントリの語彙と疑似乱数を `test_support` に集約しました（PBI-130）。

### Fixed

- **並列・検出・ページ処理の一時リソース**: `map_ordered` のスレッド生成を 1 スコープにまとめ、検出器の入力/ロジットを早期解放し、PSE の全画素確率配列を廃止、letterbox の行キャッシュを実際のタップ数に追従させ、ページワーカーが待機前に画像を解放し、`PageSource` の停止が遅いイテレータを待たないようにしました（PBI-113〜116・128）。
- **download/loader の上限・分類・信頼境界**: 資産上限を 1 テーブルに集約し、キャッシュ検証はサイズを先に確認、サイズ違反を `ModelFormat` に統一、redirect 検証を HTTP クライアントと同じ URL パーサ（`url` は ureq の既存依存を直接依存へ昇格）で行い、古い `.part` の掃除とアセット単位のプロセス間ロックを追加しました（PBI-127）。

## [0.2.7] - 2026-12-23

No breaking API changes. Adds an opt-in cross-page memory budget and internal cleanups; public APIs, normal output, and error order are unchanged. Release comparison against v0.2.6 confirmed identical text, line counts, and CER on all 46 evaluated pages (`docs/eval/2026-12-23-release-comparison.md`).

### Added

- **エンジン横断のページメモリ予算（任意設定）**: `OronoConfig::page_memory_budget_bytes` と `with_page_memory_budget_bytes` を追加しました。`Some(bytes)` のとき、エンジンが処理する各ページは RGB8 変換前に推定メモリを予約し、RAII ガードで成功・エラー・panic の全経路で解放します。予算を超える 1 ページは予算全体を予約して単独実行し、待機中は `Condvar` で起床して再試行します。既定の `None` は従来どおり上限なしで、出力・公開 API は変わりません。3600x4800 の 4 ページを concurrency 4 で処理した計測では、上限なしのピーク RSS 1059.5 MiB が 370 MiB 予算で 548.7 MiB（直列相当）になり、出力は一致しました（PBI-110、[計測記録](docs/eval/2026-12-23-pbi110-page-memory-budget.md)）。

### Changed

- **plan 事前構築の選択ロジックを純関数化**: `prebuild_missing_plans` の欠落収集・重複キー除外・残り容量切り詰め・2 件しきい値判定を、モデル不要の純関数 `select_prebuild_keys` に切り出しました。空 / 一部充填 / 満杯 / 容量 0 / 重複キー / 不正 shape 混在などを表駆動テストで固定し、実モデルの `#[ignore]` テストは配線確認として維持します（PBI-111）。
- **未コンパイル runtime のバックエンド生成エラーを単一化**: `create_backend` の `#[cfg(not(feature = ...))]` アームを、要求された `RuntimeKind` をそのまま名指す単一のフォールバックへ整理しました。`RuntimeCapabilities` を可用性の単一情報源とし、`#[cfg]` はバックエンド型の存在だけを制御します。エラー文言・公開 API・挙動は変更していません（PBI-111）。
- **tract-onnx を 0.23.11 に固定**: 0.23.12 は同一モデル・同一ページで認識中央値が約 23% 遅く、drill の一部ページで出力も変わったため、0.2.7 では 0.23.11 に固定します。0.23.12 以降へのアップグレードは PBI-112 で評価します（[リリース比較](docs/eval/2026-12-23-release-comparison.md)）。

## [0.2.6] - 2026-12-17

No breaking API changes. These internal changes keep public APIs, normal output, and error order; the `from_bytes` size limit is a new input validation boundary. Release comparison against v0.2.5 confirmed identical text, line counts, and CER on all 46 evaluated pages (`docs/eval/2026-12-17-release-comparison.md`).

### Changed

- **RGB ページから行 crop を直接サンプリング**: 認識時の全ページグレースケール変換を廃止し、各行の射影変換で RGB の 4 近傍から BT.601 グレーを計算して補間するようにしました。最大 134 MB のページ全体バッファと全画素走査を削減し、crop の値は従来の全ページグレー変換経路とビット一致します。実モデル計測では synthetic でページ中央値 -5.4%・認識中央値 -2.9%、出力一致 10/10 でした（PBI-100、[計測記録](docs/eval/2026-12-17-pbi100-103-105-measurements.md)）。
- **推論ロジットのフルコピーを廃止**: 検出器・認識器の出力を所有バッファ型（`DetectorLogits` / `RecognizerOutput` / `LogitsBuffer`）で受け渡し、`tract` の `TValue` から所有データを直接取り出すようにしました。形状・データ長の検証と出力・エラー文言は維持し、`ort` は従来どおり借用出力から 1 回コピーします。バッチ予算の 2 倍計上は保守的余裕として維持しています。計測では出力一致 10/10、synthetic 認識中央値 -2.2%、ピーク RSS の差はノイズ内でした（PBI-103、[計測記録](docs/eval/2026-12-17-pbi100-103-105-measurements.md)）。
- **letterbox の面積平均リサイズを行ストリーミング化**: 非整数倍率ダウンスケールでページ全高の水平パス中間 `Vec<f32>` を確保せず、出力行が参照する元行だけを小さなキャッシュで計算して垂直合成するようにしました。整数倍率・拡大分岐と `for_each_row_chunk_mut` の並列契約は不変で、出力テンソルと valid マスクは従来とビット一致します。3600×4800 の大画像計測では検出中央値 -6.2%・ピーク RSS -9.4%（-42.3 MiB）、出力一致 2/2 でした（PBI-105、[計測記録](docs/eval/2026-12-17-pbi100-103-105-measurements.md)）。
- **ページ準備を単一の検証済みページ型へ集約**: `RgbPage` と入力上限・`check_input_size` を中立モジュール `src/page.rs` へ移し、所有型 `PreparedPage` を導入しました。`recognize` / `detect` / `recognize_detected` の入口で重複していた `check_input_size` → `to_rgb8` → 長さ不変条件確認を `PreparedPage::from_dynamic` に集約し、内部境界は検証済みページを受け取って再検証しません。`to_rgb8()` の回数・エラー順序・出力・公開 API は不変です（PBI-107）。
- **`plan_batches` のグルーピングを線形化**: バッチ計画のグループ探索を `HashMap` によるインデックス引きへ変更し、初出順・メンバー順・mixed 判定・チャンク・予算・エラー挙動を維持しました。行数に対する計算量を O(n²) から O(n) にします（PBI-106）。

### Fixed

- **モデル読み込みと warmup の panic を `OronoError` に変換**: 単一コア相当の直列 `load_models` 経路でもローダーの panic を `BackendInit` に変換し、`OronoOcr::warmup` の recognizer 呼び出しの panic を `Inference` に変換するようにしました。並列経路と同じメッセージ形式を維持します。公開 API・成功時の挙動は変更していません（PBI-101）。
- **認識前処理と語彙エラー処理の集約**: 語彙未ロードエラーの生成を `OronoOcr::require_vocab` に、検証済みページと行を受け取る認識呼び出しを私有コア `OronoOcr::recognize_prepared` に集約しました。検出済み入力の検証・ルビ除外・RGB8 ページ準備は `prepare_recognition` にまとめ、`recognize_shared`（検出後の空判定→語彙）と `recognize_detected_shared`（空行→語彙→サイズ検証）の既存エラー順序・出力・公開 API は変更していません（PBI-109）。
- **`recognize_detected` の行 polygon 上限とメモリ見積もりの checked 化**: 1 行あたり 16,384 頂点・合計 64 MiB の polygon 上限を複製前に検査し、超過時は既存の `BudgetExceeded` で拒否するようにしました。ルビ除外・複製より前に検証し、0 寸法ページでも適用します。また `estimated_request_bytes` の乗算・加算を飽和演算にして極端な入力でも debug ビルドで overflow panic しないようにしました（PBI-108）。
- **download の一時ファイル作成・キャッシュ先・リダイレクト長を強化**: `.part` を `create_new` の排他作成（衝突時は一意名で再試行）にし、既存ファイル・シンボリックリンクを追従・上書きしないようにしました。Unix では新規キャッシュディレクトリ 0700・一時ファイル 0600、共有 `env::temp_dir()` フォールバックを廃止して `ORONO_CACHE_DIR` 設定を促す Download エラーを返します（既存の明示キャッシュ・環境変数・OS 標準キャッシュ経路は不変）。リダイレクト `Location` ヘッダは 8 KiB 超を拒否します（PBI-104）。
- **`from_bytes` に資産ごとのサイズ上限を適用**: `from_dir` と同様に、検出器・認識器は 64 MiB、`vocab.json` は 8 MiB を超える入力を SHA-256 検証やパース前に `ModelFormat` で拒否するようにしました。`verify_sha256` の有無にかかわらず適用され、0 バイト ONNX の既存エラー理由は維持します（PBI-102）。

## [0.2.5] - 2026-12-16

No breaking API changes. Internal refactors and fixes keep public APIs, normal output, error order, and CER unchanged; page RGB conversion is shared between detection and recognition and tract plan prebuilding is limited to remaining cache capacity.

### Changed

- **ページ画像の RGB 変換を1回に共有**: `OronoOcr::recognize_shared` が検出と認識で別々に `DynamicImage::to_rgb8()` を呼んでいたのを、変換済みの RGB8 ページを内部型 `RgbPage` で共有する形にしました。公開 API・出力・エラー順序は変更していません（PBI-97）。
- **ランタイム能力の定義を内部で集約**: ランタイムのコンパイル可否と `intra_threads` / `plan_cache_capacity` / `detector_threads` の対応可否を1つのクレート内部の能力定義にまとめ、設定検証・ランタイム初期化・バックエンド生成が同じ情報源を参照するようにしました。挙動・エラー文言・公開 API は変更していません（PBI-98）。

### Fixed

- **tract の plan 事前構築をキャッシュの残り容量の範囲に限定**: `plan_cache_capacity` が設定され、キャッシュが一部埋まっている場合に、事前構築が残り容量を超えて既存 plan を LRU で追い出す可能性を修正しました（PBI-99）。
- **Checking Team レビュー指摘の修正（PBI-97〜99 の内部検証とテスト補強）**: 行検証・ルビ除外をフルページ RGB 変換より前に行う順序へ戻し、`RgbPage` のバッファ長・入力上限検証を検出・認識の入口に追加しました。公開 API・出力・エラー順序は変更していません。あわせてエラー順序・`RgbPage` 検証の回帰テストと部分充填キャッシュのテストを追加し、PBI 文書とコメントの記述を実装に合わせて修正しました。

## [0.2.4] - 2026-12-16

No breaking API changes. Internal refactors keep public APIs, normal output, and CER unchanged; the `recognize_pages` concurrency fix applies to builds with both `tract` and `ort` features enabled, and `from_pretrained` now returns non-recoverable local errors unchanged.

### Fixed

- **tract/ort 間のモデル入出力契約を 1 箇所に集約**: モデルの入出力テンソル名・検出器入力長検証・認識器 `shape4` 選択・検出器/認識器ロジットの形状検証とフラット化を `src/backend/mod.rs` の共有定数・関数にまとめました。エラー種別・文言、正常時の出力、公開 API は変更していません（PBI-91）。
- **worker の panic→エラー変換を共通ヘルパへ集約**: 並列 worker・検出器・モデルロード・ページ処理の panic 変換と、`InferenceBackend` / `ExclusiveInferenceBackend` の既定 `run_recognizer_batches` の重複本体を共通ヘルパと共有関数にまとめました。既存のエラー種別・接頭辞・メッセージと公開 API は変更していません（PBI-96）。
- **`recognize_pages` の並列判定を実行時バックエンド能力へ変更**: `ort` feature を有効にしたビルドでも、実行時に `RuntimeKind::Tract` を選択していれば `PagesOptions::concurrency` に従って複数ページを並列処理するようになりました。これまでは `cfg!(feature = "ort")` により tract でも常に 1 ページずつ直列処理されていました。`ort` バックエンドは従来どおり直列化されます（PBI-93）。
- **`OronoOcr::from_pretrained` のフォールバックを再取得可能な失敗だけに限定**: キャッシュ読み込みの失敗が `MissingModelFile` / `ChecksumMismatch` / `ModelFormat` のときだけダウンロードと再ロードを試み、`Io` や `InvalidVocab` は元のエラーをそのまま返すようにしました（PBI-94）。
- 認識バッチ計画を純粋な計画ロジックへ分離し、ルビ除外フィルタの適用を検出・認識の両経路で共有しました（PBI-92）。

### Changed

- **aarch64 向け検出器 `ReduceMax` の NEON 高速化 (tract、出力不変)**: 検出器の軸 2・軸 3 方向 `Reduce<Max>` を aarch64 NEON で実装し、スカラー実装と同じ NaN・`-0.0` の比較規則を保ちました。全 46 評価ページで認識テキストと縦横別行数が一致し、CER は不変でした。Apple M1 での v0.2.3 → v0.2.4 比較（interleaved A/B、3 ラウンド）では、synthetic でページ中央値 -2.2%・検出中央値 -2.9%、long_lines/set で -1.1%・-1.9%、set127_10 で +0.1%・-2.9% でした。詳細は `docs/eval/2026-12-16-release-baseline-comparison.md` を参照してください。

## [0.2.3] - 2026-12-15

No breaking API changes. The new exact frame width option is opt-in and keeps the 8-frame bucket default, and the detector `ReduceMax` optimization keeps logits and output unchanged.

### Added

- **Optional exact recognizer frame width**: `OronoConfig::exact_frame_width` / `with_exact_frame_width(bool)` (default `false`) runs the recognizer at each line's rectified frame width instead of the default 8-frame bucket. On the reliable ground-truth evaluation datasets (synthetic, long_lines/set, long_lines/set127_10), recognized text and per-orientation line counts were identical to the default and CER was unchanged; the drill set (whose ground truth is provisional) changed on 10 of 16 pages, so real-page accuracy is not claimed. Interleaved A/B on 127-line pages gave page median -32.0%, p95 -47.7%, recognition median -41.8%, and peak RSS -27.4%; synthetic gave page median -2.8%, recognition median -17.9%, peak RSS -3.4%, and identical output. Combining this option with `plan_cache_capacity: Some(n)` for `n > 0` is rejected as `InvalidConfig` because exact widths multiply fixed-shape plans (about 20 MiB each). `eval_bench` gained `--exact-frame-width`. Output may differ from the default; the setting is opt-in. See `docs/eval/2026-12-15-pbi78-exact-frame-width.md` (PBI-78).

### Changed

- **Faster detector `ReduceMax` (tract, same output)**: the three axis-2 `Reduce<Max>` nodes over `[1, 64, 256, 256]` were replaced after optimization with a custom row-contiguous reducer (`ReduceMaxAxis2`) that keeps tract's fold order and `>` comparison semantics. Detector logits are bit-identical (real-model `#[ignore]` test, 2,097,152 values), and all 46 evaluated pages produced identical text and per-orientation line counts. On an Apple M1, the op profile dropped from about 25-27 ms to 7.8 ms across the three nodes; interleaved A/B on the synthetic set (3 rounds, `--warmup 1 --runs 3`) gave page median -4.1% (365.4 -> 350.4 ms), p95 -7.6%, detection median -3.8%, and peak RSS +2.1% (within noise). See `docs/eval/2026-12-15-perf-round2-results.md` (PBI-79 / PBI-90).

## [0.2.2] - 2026-12-15

No breaking API changes: all additions are backwards-compatible (`OronoOcr` is now `Send + Sync` with `&self` methods, `recognize_pages` / `recognize_pages_with` and `PagesOptions`, `OronoConfig::detector_threads`, and opt-in `OronoConfig::exclude_ruby_lines`). With the default configuration, recognized text and per-orientation line counts matched 0.2.1 on all 46 evaluated pages. The single-page default path stayed within noise; the shared-engine and concurrent-page APIs and ruby exclusion are opt-in.

### Added

- **Optional ruby (furigana) line exclusion**: `OronoConfig::exclude_ruby_lines` / `with_exclude_ruby_lines(bool)` (default `false`) drops lines only by geometry: a thin, short line running parallel and adjacent to a clearly wider body line and overlapping it along the reading axis. Detection scores and areas are not used. On the four local evaluation datasets (46 pages, Apple M1, release), the synthetic `vertical_ruby` CER dropped from 0.6757 to 0.0000 (overall synthetic mean CER 0.1383 to 0.0032; lines 16 to 4 per page) while the other 44 pages (other synthetic categories, long_lines, drill) produced identical text and line counts. The heuristic may drop real body lines on unusual layouts, so it stays opt-in. `eval_bench` gained `--exclude-ruby`. See `docs/eval/2026-12-15-perf-round2-results.md` (PBI-69).
- **Concurrent page API**: `OronoOcr::recognize_pages` and `recognize_pages_with`, plus `PagesOptions { concurrency }` (default `2`, `0` treated as `1`). Pages are processed with `std::thread::scope` without requiring `'static` inputs; results are returned in input order, per-page errors (including `InputTooLarge` and worker panics) do not stop other pages, and at most `concurrency` page images are held at once. Returning `ControlFlow::Break` from the `recognize_pages_with` sink stops new pages while in-flight ones finish. `PagesOptions::concurrency` is clamped to the host's available parallelism (`0` is treated as `1`), and a panic from the page iterator is reported as a per-page `OronoError::Inference` with no further pages pulled. Builds with the `ort` feature process pages one at a time. On an Apple M1, the default 2-page concurrency processed 4.078 pages/s vs 3.016 for concurrency 1 (+35.2%) on the 10-page synthetic set and 2.054 vs 1.270 (+61.7%) on the 16-page drill set, with peak RSS 515.8 MiB vs 374.7 MiB on synthetic; all 46 evaluated pages matched `recognize` on text and per-orientation line counts. See `docs/eval/2026-12-15-perf-round2-results.md` (PBI-80).
- **Shared engine (`OronoOcr: Send + Sync`)**: a single `OronoOcr` can be shared across threads. New `&self` methods `recognize_shared`, `detect_shared`, and `recognize_detected_shared` run concurrently; the existing `&mut self` methods delegate to them, so existing callers are unchanged. With the default configuration (no fixed-shape recognizer plans), concurrent pages infer independently and share the detector's thread pool; with `plan_cache_capacity: Some(n)` (n > 0), recognizer calls stay serialized by an internal mutex, and capacity 0 takes no lock. On an Apple M1, 2 concurrent pages processed 4.113 pages/s vs 3.006 serial (+36.8%) on the 10-page synthetic set and 2.050 vs 1.273 (+61.1%) on the 16-page drill set, with identical text; peak RSS rose from 370.0 to 519.6 MiB on synthetic (the duplicated-engine 2-way run used 579.5 MiB). All 46 evaluated pages matched serial output on text and per-orientation line counts, including with `plan_cache_capacity: Some(4)`. The default single-page path stayed within noise (page median +0.6%). The `ort` backend keeps its serialized behavior via an internal mutex wrapper. See `docs/eval/2026-12-15-perf-round2-results.md` (PBI-76).
- **`OronoConfig::detector_threads` / `with_detector_threads` (tract only)**: sets the detector's private thread-pool size. `None` (the default) keeps the previous automatic setting, the host's available parallelism clamped to 1..=4; `Some(n)` uses exactly `n` threads (`1` runs single-threaded without a pool), and values above the host core count are allowed. `Some(0)` and combining it with `RuntimeKind::Ort` are rejected as `InvalidConfig` (the `ort` backend takes `intra_threads`). On an Apple M1, 8 threads shortened detection by 7.4% and whole-page time by 6.4% on the synthetic set, with identical output. `eval_bench` gained `--detector-threads <N>`.
- **Recommended build profiles in README**: documents `[profile.release] lto = "fat"` with `codegen-units = 1` (page median -5.3%, load -6.7% on Apple M1 synthetic pages, about 5.5 minutes for a clean build) and `[profile.dev.package."*"] opt-level = 3` (a debug page from about 9.0 s to about 1.1 s), noting that a library's own profile settings do not reach downstream builds. `docs/pdfukei-integration.md` links to the section. See `docs/eval/2026-12-15-perf-round2-spike.md` (H8).

### Changed

- **Faster detection (tract)**: each of the detector's six DyReLU-style activations now computes its matmul as four per-group matmuls instead of slicing a stride-4 reshape, which removes 24 one-megaelement `Slice` copies per page. Detection median is -25% to -27% and the page median -6% to -21% depending on how much recognition the page needs. Logits are bit-identical and recognized text matched on all 46 evaluated pages. See `docs/adr/0004-detector-inference-tuning.md`.
- **Faster recognition with the default (symbolic) plan (tract)**: the recognizer's `Max(x, 0)` (ReLU) nodes are rewritten to a unary op, because tract cannot pick its fast by-scalar kernel for symbolic dimensions. Recognition median is -20% to -25% with no change in load time or peak RSS. Logits are bit-identical for the symbolic plan and for fixed-shape plans (`plan_cache_capacity: Some(n)`), and recognized text matched on all 46 evaluated pages. See `docs/adr/0005-recognizer-plan-cache-option.md`.
- **Faster `OronoOcr` construction (tract)**: the detector and both recognizers are now parsed and optimized on separate threads, and with the default `plan_cache_capacity` (`0`) the recognizers' symbolic plans are built during loading instead of on the first page. Load time is about -34%, and the first page no longer pays for the plans (p95 -6% to -17%). Peak RSS rises by 3% to 12% in the evaluated workloads because the three optimizations run at once. Errors are unchanged: the first failure in detector, vertical, horizontal order is returned, and a panicking loader becomes `BackendInit`.

## [0.2.1] - 2026-12-15

No breaking API changes: `cargo semver-checks` against 0.2.0 passes (208 checks). The default recognizer behavior changed, trading some speed on repeated or dense layouts for much lower memory (see Changed).

### Added

- **`OronoConfig::plan_cache_capacity` / `with_plan_cache_capacity` (tract only)**: sets how many fixed-shape recognizer plans are cached in a least-recently-used cache. `None` uses the built-in default, which is now `0` (see Changed). `Some(32)` restores the 0.2.0 behavior. Combining `Some(_)` with `RuntimeKind::Ort` is rejected as `InvalidConfig`. See `docs/adr/0005-recognizer-plan-cache-option.md`.
- `eval_bench` example: `--plan-cache-capacity <N>`, `--det-score-threshold <F>`, and `--det-min-area <N>`. Default detection thresholds are unchanged. Raising them removes ruby (furigana) lines on the synthetic set, but it also drops short body lines such as question and page numbers (see `docs/eval/2026-12-15-tuning-round.md` §7).

### Changed

- **Combined effect of the changes below** (0.2.0 vs this release, default config, warm, interleaved A/B on macOS arm64):
  - Page median: -67% on the synthetic set, -66% on 32-line pages, -25% on 127-line pages.
  - Load time: about -37% to -41%.
  - Peak RSS: -57% on the synthetic set, -11% on 32-line pages, -22% on 127-line pages.
  - Recognized text was identical on every evaluated page.
  - See `docs/eval/2026-12-15-tuning-round.md` §9.1.
- **Memory-first recognizer default (tract)**: with `plan_cache_capacity: None`, no fixed-shape recognizer plan is cached any more. Every request runs on one shape-generic plan per orientation. 0.2.0 cached up to 32 fixed-shape plans of roughly 20 MiB each. Compared with a 32-plan cache in this release:
  - Peak RSS: -60% on the synthetic set, -47% on 16 drill pages.
  - Recognition is slower when the same shapes repeat (+38% on the synthetic set when every shape was already cached) and on dense pages (page median +39% on 127-line pages). It is faster when each page is processed once (synthetic page median -3.5%).
  - Recognized text matched on all 56 evaluated pages. Horizontal logits can differ between the two plan kinds, so identical output is not guaranteed.
  - Call `with_plan_cache_capacity(Some(32))` to restore the 0.2.0 behavior for throughput-oriented workloads.
  - See `docs/adr/0005-recognizer-plan-cache-option.md` and `docs/eval/2026-12-15-tuning-round.md` §9.
- **Faster tract detector (same output)**: the Koume detector graph now replaces `ReduceMax` over a length-2 axis with an element-wise `Max` of two slices (tract evaluated the reduction with one kernel call per output element, about 100 ms per node, six nodes per page). The detector plan also runs on a private pool of up to 4 threads (`tract-linalg` `multithread-mm`, pure-Rust `rayon`). tract's process-wide default executor is not touched. Detector logits are bit-identical to the previous single-threaded plan (real-model `#[ignore]` test), and recognized text matched on every evaluated page. Measured with `scripts/bench_ab.py` (release, macOS arm64, 8 cores, interleaved A/B, medians of 3 rounds) on the 10-page synthetic set: page median 1362 ms -> 423 ms (-69%), detection 1293 ms -> 349 ms. Peak RSS of the benchmark process rose 692 MiB -> 735 MiB (+6%); the multi-threading-only candidate did not change RSS, so the increase is attributed to the slice intermediates (not separately measured). See `docs/adr/0004-detector-inference-tuning.md` and `docs/eval/2026-12-15-tuning-round.md`.
- **Faster tract model loading**: each recognizer ONNX file is parsed once (was twice), and the shape-generic recognizer plan is built on first use instead of at load time. `OronoOcr::from_dir` on the synthetic benchmark went from 774 ms to 455 ms (-41%, same conditions as above); page timings and output are unchanged. A shape-generic plan that fails to build now surfaces as `OronoError::Inference` on the request that needs it, instead of `OronoError::BackendInit` at load.
- **Parallel fixed-shape plan builds (tract, non-zero `plan_cache_capacity` only)**: when a page needs two or more recognizer shapes that are not cached yet, their fixed-shape plans are built on the recognizer workers before inference, rather than one at a time on the calling thread. Each shape is built once, and no more plans are built than the cache can hold. On the synthetic set with each page processed once, recognition median went from 130 ms to 110 ms (-15%) and page median from 479 ms to 462 ms (-3.5%). With every shape already cached, all metrics stayed within noise. Recognized text was identical on every evaluated page.

## [0.2.0] - 2026-12-14

### Breaking changes

The list below was derived from `cargo semver-checks --baseline-rev v0.1.2 --release-type patch` (3 lints failed) plus manual review of behavior changes that the tool does not report. Rewrite examples are in the "Migrating from 0.1 to 0.2" section of the crate-level rustdoc (docs.rs).

- **`OronoConfig` is `#[non_exhaustive]`** (`struct_marked_non_exhaustive`). Struct literals and `..OronoConfig::default()` no longer compile downstream. Use `OronoConfig::default().with_runtime(..)`, `.with_det_score_threshold(..)`, `.with_det_min_area(..)`, `.with_max_batch_size(..)`, `.with_verify_sha256(..)` and `.with_intra_threads(..)`.
- **`OronoError` is `#[non_exhaustive]`** (`enum_marked_non_exhaustive`). `match` needs a wildcard arm.
- **`RuntimeKind` is `#[non_exhaustive]`** (`enum_marked_non_exhaustive`). `match` needs a wildcard arm.
- **`OronoError::Io` changed shape** (`enum_tuple_variant_changed_kind`): `Io(std::io::Error)` is now `Io { operation: &'static str, path: PathBuf, source: std::io::Error }`. The display message includes the operation and path.
- **`From<std::io::Error> for OronoError` was removed** as a consequence of the `Io` change; convert explicitly or map into your own error type.
- **`intra_threads = Some(_)` with `RuntimeKind::Tract` is now `OronoError::InvalidConfig`** (previously silently ignored). Not reported by semver-checks.
- **`Debug` for `ModelBytes` prints byte lengths only** (previously the full byte contents). Not reported by semver-checks.
- **Stricter limits and output contract** (not reported by semver-checks): inputs that were previously accepted now return `InputTooLarge`, `BudgetExceeded`, `ModelFormat`, `Io` or `UnexpectedOutputShape`, and short lines may be recognized differently because every request runs at the bucket width. See Changed and Fixed below for the exact limits.

### Added

- `OronoConfig::with_runtime`, `with_det_score_threshold`, `with_det_min_area`, `with_max_batch_size`, `with_verify_sha256`, `with_intra_threads`.

### Changed

- Docs links that pointed at `docs/` (excluded from the published package) are now absolute URLs.
- A unit test keeps the `max_batch_size` rustdoc (worker count, 256 MiB budget, multiplier 6) in sync with the internal constants.
- README version wording now matches `Cargo.toml` and the PBI ledger, and `docs/release-checklist.md` records the sync step for future releases.
- `recognize_detected` rustdoc now lists the error precedence in the implemented order: `InputTooLarge`, degenerate-quad `Inference`, then `BudgetExceeded`.
- **Redirect policy tightened**: the CDN apex is derived from the allowed suffix, and the origin-port exception now also requires the origin scheme (`http://host:9999` no longer legitimizes `https://host:9999`).
- **Projective inversion now checks every output entry**: after the subnormal-determinant guard, `invert_homography` verifies that all nine components are finite. Cancellation in the determinant (for example `det ~ 2e-16` next to a `1e308` cofactor) could still overflow an individual entry to `inf`; a regression test pins that exact input.
- **Plan cache is now LRU (was FIFO)**: hot `(orientation, batch, frames)` plans survive one-off scans. A pure cyclic scan over more keys than the capacity still misses every revisit; the 32-entry capacity, not the eviction policy, is what covers a page. Measured on a synthetic mixed page (debug build, `#[ignore]` real-model test): caching 32 plans raises RSS by roughly 0.4-0.5 GiB (about 13-17 MiB per plan, an upper bound that includes allocator retention). On 28 local real pages (release build, one backend across all pages) the cache filled to 32 entries and RSS grew from about 141 MiB to about 929 MiB (up to about 25 MiB per plan, same caveats), while a single page needed at most 18 distinct keys. See `docs/adr/0002-plan-cache-capacity.md`.
- **Recognizer plan cache holds 32 plans (was 16)**: on synthetic pages, a horizontal-only 31-line page needed 15-16 distinct `(batch, frames)` keys and a mixed horizontal+vertical page needed 32; above capacity the FIFO cache missed on every revisit. The warmup shapes are unchanged. See `docs/adr/0002-plan-cache-capacity.md` for the measurements and what was not measured (other document types and resolutions, exact per-plan breakdown).
- **Single-line chunks now run at the bucket width**: a chunk with one line used to be inferred at the line's own frame count, so short lines could lose trailing characters depending on `max_batch_size` (for example `(5` instead of `(5)`). On the real models, 36 text differences across `workers = 1, 2, 4` and `max_batch_size = 1, 4, 16` on one mixed page dropped to 0. Output may differ from earlier versions for short lines. Measured on three local pages only; see `docs/adr/0003-text-invariance-under-batching.md`.

### Fixed

- **Model download is bounded and keeps real errors**: each asset body is capped at 256 MiB by bytes actually read (not by `Content-Length`), a body shorter or longer than its declared length fails as truncated, asset file names must be a single path component, and a failed rename reports the second attempt's error while never deleting a valid file another process installed.
- **Detector letterbox no longer exceeds its worker budget**: the three colour planes share one worker budget (the total thread count stays within `workers`), and the valid rectangle is documented as a subset of the content rectangle. Detector tensors are unchanged.
- **Download redirects reject userinfo and unsafe authority characters**: an authority containing `@`, `\`, whitespace or control characters is refused, because the host check and the HTTP client's WHATWG parser could otherwise disagree about which host `https://evil.example\@us.cdn.hf.co/x` names.
- **Degenerate quads and non-finite logits are reported per line**: `recognize_detected` returns `OronoError::Inference` naming the original line index, orientation and quad for a quad with a NaN/infinite coordinate or a singular homography (previously such quads produced a fabricated 2-pixel crop), and for non-finite logits found while decoding a line's own steps. Non-finite values in bucket padding steps beyond a line's frames are still ignored.
- **Backend panics and invalid buffer lengths become `OronoError::Inference`**: a panic inside the detector backend, the recognizer batch runner or a single-chunk parallel fast path is caught and reported with its payload summary. A non-contiguous tract view returns an error in debug builds too. Recognizer input validation (`batch >= 1`, `frames >= 1`, exact length) is shared by the tract and ort backends. `expand_detector_logits`, `contour_for_label` and the letterbox builder reject mismatched buffer lengths, and a contour walk cut short by the anti-hang guard is dropped instead of returned as a closed contour.
- **Empty model files are rejected with `OronoError::ModelFormat`**: an empty ONNX file is now reported as `ModelFormat` (new variant, `#[non_exhaustive]` enum) by `from_dir` / `from_bytes` even with `verify_sha256 = false`, instead of surfacing later as `BackendInit`. ONNX has no magic bytes, so only emptiness is checked; non-empty corrupt files still fail at backend initialization.
- **`from_pretrained` reads and hashes cached models once**: it first loads and verifies the cache directly, and only falls back to the downloader when that fails. Previously the downloader hashed every cached file and `from_dir` then read and hashed it again. `from_bytes` no longer copies the model bytes (internal change; the public signature is unchanged, so there is no new entry under Breaking changes).
- **Bounded detector input size**: `detect` / `recognize` now return the new `OronoError::InputTooLarge` for images with a side above 65,535 px or more than 2^27 pixels, checked from the dimensions before any RGB conversion or resampling buffer is allocated. Previously, extreme aspect ratios such as 1x100,000,000 could abort the process on allocation failure. Normal page sizes and detection results are unchanged.
- **`recognize_detected` applies the image-size limit**: oversized images now return `OronoError::InputTooLarge` before the RGB/gray conversion, matching `detect` / `recognize`; an empty line list still returns early without inspecting the image.
- **`OronoOcr::from_dir` bounds file reads**: each of the four assets is checked for being a regular file and for a per-file size limit (64 MiB for the ONNX models, 8 MiB for `vocab.json`) before it is read, so oversized files and FIFOs now fail with `OronoError::Io` instead of exhausting memory or blocking. Symlinks are followed. Models above these limits are now rejected; no API signatures changed.
- **Recognizer input-length validation no longer overflows**: `validate_recognizer_input` uses checked multiplication, so an extreme `frames` value returns `OronoError::Inference` in both debug and release builds instead of panicking (debug) or wrapping into a false `Ok` (release).
- **Projective inversion rejects non-finite results**: `invert_homography` returns `None` when `1 / determinant` is not finite (subnormal determinant), so a degenerate quad is reported instead of warping to bogus coordinates. `is_degenerate` and `rectify_line` now agree on the same quads (tested).
- **Recognizer output-length check cannot overflow**: `members.len() * steps * VOCAB_SIZE` uses checked multiplication and reports `UnexpectedOutputShape` instead of panicking (debug) on an absurd backend `steps`.
- **Row-chunk preprocessing rejects partial rows**: `for_each_row_chunk_mut` returns `OronoError::Inference` when the buffer length is not a multiple of the row length, instead of handing a short row to the callback (which could then index out of bounds).
- **Recognizer output-contract errors name the line**: a `steps` count smaller than a line's frame count reports the original line index, orientation and quad in `UnexpectedOutputShape`; `steps == 0` stays a request-level error with no line (no line can be identified).
- **Download redirects are restricted to the origin and `*.cdn.hf.co`**: the client no longer trusts every `*.hf.co` / `*.huggingface.co` host (or any port on them), matching the hosts actually observed serving the pinned assets (2026-12-14). The origin's own port stays usable for local/test servers; other explicit ports must be 443 (`https`) or 80 (`http`).
- **Stricter recognizer output contract**: the tract backend now selects the recognizer output by its `logits` label (as the detector does) instead of taking the first output, and a failing `output_outlets()` is reported as `BackendInit` with the root cause instead of surfacing as "missing output". Concretizing a recognizer plan now requires both the `batch` and `length` symbols. `recognize_detected` returns `OronoError::UnexpectedOutputShape` when a backend reports `steps == 0` or `steps` smaller than a line's frame count, instead of silently dropping trailing characters; larger `steps` from bucket padding stays valid. The ort backend already selected `logits` by name.
- `recognize_detected` now bounds memory for untrusted line lists: the rectified crops of the whole page are checked against a 256 MiB budget before any crop is allocated, and each recognizer request (packed input plus logits counted twice for the `to_vec` copy) is shrunk or rejected to fit. Over-budget input returns the new `OronoError::BudgetExceeded` instead of allocating.

## [0.1.2] - 2026-12-13

### Changed

- **Internal CPU parallelism without API changes**: detector letterbox/normalization and per-region geometry mapping, line rectification, `tract` recognizer batches, and CTC decoding now use bounded `std::thread::scope` workers. Public types, function signatures, `OronoConfig`, and runtime feature behavior are unchanged; no new dependency was added. Measured on a 20-line synthetic page: recognition median 877.4 ms -> 511.1 ms, page total 5368.6 ms -> 3944.3 ms (-26.5%); synthetic 10-page CER values are unchanged.
- **Recognizer frame bucketing without API changes**: nearby line lengths now share an internal 8-frame input bucket with white padding, while CTC decoding remains limited to each line's original frame prefix. Same-length groups retain parallel splitting; mixed-length groups stay batched. Synthetic 10-page CER values are unchanged (0.00pt difference); measured recognition median 113.4 ms -> 79.2 ms in the final comparison run.
- **Recognizer confidence is not bit-stable on mixed-length pages**: bucketing and single-line exact-frame inference change the model input width, so `recognition_confidence` may differ from v0.1.1 even when decoded text and detection geometry are unchanged (measured maximum `3.84e-2` on synthetic pages; one 7-line mixed page changed only 2 lines). Callers that use fixed confidence thresholds must re-check them.
- **Lower-allocation `tract` tensor conversion**: detector and recognizer inputs now use `Tensor::from_shape` directly instead of copying through an intermediate `Vec`/`ndarray`, and contiguous outputs are flattened with a bulk slice copy. Public API and decoded text are unchanged. Alternating before/after runs showed overall median 1667.8 ms -> 1645.2 ms and recognition median 100.2 ms -> 93.8 ms; peak RSS decreased by about 5 MB and synthetic CER remained identical.
- **Faster CTC confidence calculation**: softmax denominators now use `f32::exp` while accumulation remains `f64`. Decoded text is structurally unchanged (`exp` only affects the confidence, never argmax or CTC collapsing); a 200-step microbenchmark showed about 22% lower decode time, and real-model synthetic pages had a maximum confidence difference of `5.96e-08` across 92 lines (bounded by four ULP of `f32` in the equivalence tests).
- **Recognizer peak-memory characteristics measured and documented**: on synthetic long-line pages (all lines bucketed to 32 frames), logits residency (`batch × steps × 8708 × 4 B`) is retained until the whole page is decoded, so it does not depend on the worker count, while the concurrent `tract` working set does. Peak RSS went from about 309 MB (1 line/page) to 451 MB (32 lines, 4 workers) and 1.18 GB (127 lines, 4 workers); forcing serial recognizer execution gave 536 MB and 596 MB respectively. The documented estimation formula is therefore a lower bound. `OronoConfig::max_batch_size` now documents the memory trade-off; behavior is unchanged.
- **Bounded recognizer concurrency without API changes**: concurrent recognizer requests are now capped by an internal 256 MiB budget and a working-set multiplier of 6: `inflight = min(parallelism, budget / estimated_request_bytes)`, where the estimate covers packed input, logits and `tract`'s working set. Batch composition, padding width, decoded text and confidence are unchanged. On synthetic long-line pages, the 127-line page peak RSS fell from 1.18 GB to 597 MB (close to serial), while 32-line and 1-line pages stayed within measurement noise.

### Fixed

- **Inconsistent crop buffers return errors**: `append_padded_crop` now validates `crop.data.len() == frames * 16 * 64` and rejects a bucket narrower than the crop with `OronoError::Inference` instead of risking an out-of-range slice panic. Normal output is unchanged.
- **Non-finite logits are rejected**: CTC decoding now returns `OronoError::Inference` when a logit row contains `NaN` or `±Infinity`, instead of silently dropping characters or reporting a zero confidence. Finite real-model output is unchanged (synthetic 10-page CER `13.83%`, mixed-page recognition median 62.4 ms).

## [0.1.1] - 2026-12-12

### Fixed

- **Eval doc baseline JSON keys**: `docs/eval/2026-12-12-ppocrv6-comparison.md` §1.3 example now includes the keys actually read by `load_baseline_json` (`engine_name`, `median_ms`) alongside the legacy spellings (`name`, `median_ms_per_page`). With only the legacy keys, the CPU-speed verdict silently stayed `PENDING`.

### Added

- **Real-scan supplement (numbers only)**: `docs/eval/2026-12-12-ppocrv6-comparison.md` §5 records a private-scan comparison (9-page Japanese scan PDF split into 16 single pages, no ground-truth transcription): `tract` median 2156.3 ms/page vs PP-OCRv6 (`medium`) 3216.0 ms/page (**PASS**, 1.49x with differing timing definitions noted), accuracy verdicts **PENDING** awaiting GT transcription. No image or text content is recorded; all local artifacts remain under gitignored `eval-local/`.

## [0.1.0] - 2026-12-12

### Added

- **Public OCR API**: Independent `OronoOcr` entry point (`from_dir`, `from_bytes`, `warmup`, `detect`, `recognize_detected`, `recognize`) and self-contained data types (`Orientation`, `DetectedLine`, `TextLine`, `OronoConfig`, `RuntimeKind`, `ModelBytes`, `OronoError`) without coupling to downstream reading-order engines.
- **Offline Model Loader & Integrity Verification**: Single-read loader for the 4 official Orono Tiny assets (`koume_int8_light.onnx`, `kibinago_v_int8.onnx`, `kibinago_h_int8.onnx`, `vocab.json`, total 21.96 MB) with pinned SHA-256 verification and strict 8,708-entry CTC vocabulary contract validation.
- **Pure-Rust Koume Line Detection Pipeline**: OpenCV-free implementation of `1024x1024` letterbox (`INTER_AREA`-equivalent resampling, white padding, ImageNet normalization, separable affine valid mask), Progressive Scale Expansion (PSE), Moore-neighbor outer contour extraction + Douglas-Peucker approximation, rotating-calipers `minAreaRect`, writing-direction classification, and inverse coordinate mapping.
- **Pure-Rust Kibinago Line Recognition Pipeline**: OpenCV-free BT.601 grayscale conversion, bilinear perspective rectification (`64px` short side, `16px`-aligned long side, white border), `(orientation, frames)` batching (up to `max_batch_size`), and CTC greedy decoding with per-line softmax confidence scoring.
- **Dual Inference Runtimes**:
  - Default pure-Rust backend (`default = ["tract"]`) powered by `tract-onnx` with symbolic/bucketed INT8 QDQ execution and zero native dependencies.
  - Optional native ONNX Runtime backend (`--features ort`) using `ort` (`load-dynamic`) with explicit `ORT_DYLIB_PATH` loading and configurable `intra_threads`.
- **Optional Pure-Rust Model Downloader (`--features download`)**: `OronoOcr::from_pretrained` powered by `ureq` + `rustls` (no OpenSSL or `tokio`), fetching from pinned Hugging Face commit `c099dc2d03286baaf9605e90c12b2843df8b488c` with streaming SHA-256 verification, same-directory `.part` atomic rename, offline cache reuse, and failure cleanup.
- **Evaluation Harness & Benchmarks**: `examples/eval_bench/` CLI (CER, median/p95 latency, detect/recognize breakdown, Pass/Fail judgment table, `--redact-text` privacy default, debug-build warning), `scripts/generate_synthetic_eval.py` (rights-cleared 5-category generator), and `docs/eval/2026-12-12-ppocrv6-comparison.md` (synthetic `--release` measurements and empirical ruby behavior findings).
- **`pdfukei` Integration Guide & Reference Adapter**: `docs/pdfukei-integration.md` and standalone tested `examples/pdfukei_adapter.rs`.
- **Architecture & Legal Hygiene**: `docs/adr/0001-runtime-selection.md`, dual `MIT OR Apache-2.0` licensing, `NOTICE`, `CONTRIBUTING.md`, `SECURITY.md`, and GitHub Actions CI.
