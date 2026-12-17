# Rust エンジニアリング改善ラウンド（2026-12-17）

セキュリティ / 堅牢性 / 高速性 / 省資源の 4 観点で現行コード（基準 `main` `d38c05c`）をレビューし、
発見事項を PBI 化して RICE で優先度付けしたラウンドの台帳。

## フェーズ0: 既存バックログ・既実装の確認

- 検索対象: `src/` 全体、`tests/`、`pbi/`、`pbi/archive/`、`docs/eval/`、`plans/2026-12-16-1843-review-39a8241.md`。
- 既存 backlog の非重複確認:
  - PBI-53（redirect の相対 Location 解決）: `src/download.rs:323-360` で未実装のまま。今回の PBI-104 では扱わず、`Location` 長上限のみ別観点として PBI-104 に含める。
  - PBI-61・62・87: 再開条件待ちの backlog。今回は新規候補に含めず保持する。
  - PBI-95（公開エラー型の構造化）: `src/error.rs` は未着手のまま。今回の PBI は既存 variant を維持し、重複させない。
  - 既存レビュー `plans/2026-12-16-1843-review-39a8241.md` の未修正 Medium 2 件を PBI-107 / PBI-109 に、未修正 Low 3 件を PBI-111（backlog）に反映した。
- 各発見事項の未実装確認（2026-12-17、すべて未実装）:
  - 全ページ `to_gray` 変換: `src/recognize/mod.rs:590`、`src/recognize/rectify.rs:29-38,160-180`。
  - 直列ローダー panic / warmup の未ガード: `src/backend/tract.rs:564`、`src/lib.rs:351`。
  - `from_bytes` のサイズ上限なし: `src/loader.rs:105-117,182-220`。
  - ロジット `to_vec()` コピー: `src/backend/mod.rs:202-238`。
  - `.part` の `File::create` と共有 temp フォールバック: `src/download.rs:431,88`。
  - letterbox の全高 `horiz` バッファ: `src/detect/letterbox.rs:167-203`。
  - `plan_batches` の O(n²) グループ探索: `src/recognize/mod.rs:212`。
  - `RgbPage` の検出モジュール配置と準備手順 3 重複: `src/detect/mod.rs:48-118`、`src/lib.rs:382-397`、`src/recognize/mod.rs:541-562`。
  - polygon 未検査複製・未検査乗算: `src/recognize/mod.rs:105-110,371-394`、`src/ruby.rs:145-152`、`src/recognize/mod.rs:640-651`。
  - `recognize_shared` と `recognize_detected_shared` の語彙エラー重複: `src/lib.rs:374-397,432-444`。
  - ページ間で共有されないメモリ予算: `src/pages.rs:191-259`、`src/recognize/mod.rs:40-48`。
  - レビュー残務 Low: `src/backend/mod.rs:279-320`、`src/types.rs:74-103`、`src/backend/tract.rs:353-395`。

## フェーズA: 発見事項の整理

### セキュリティ

| 所見 | 根拠 | PBI |
|---|---|---|
| `.part` が既存ファイル/シンボリックリンクを追従・上書きし得る | `src/download.rs:431` | 104 |
| キャッシュ先未決定時に共有 `/tmp` へフォールバックする | `src/download.rs:88` | 104 |
| 新規作成するキャッシュ/一時ファイルのパーミッション制限がない | `src/download.rs:211,431` | 104 |
| `Location` ヘッダ長の上限がない | `src/download.rs:386-394` | 104 |
| `from_bytes` が資産サイズ上限を検査せずパース・ハッシュする | `src/loader.rs:105-117` | 102 |

### 堅牢性

| 所見 | 根拠 | PBI |
|---|---|---|
| 直列ローダー経路で panic が `BackendInit` に変換されない | `src/backend/tract.rs:564` | 101 |
| `warmup` の recognizer 呼び出しが panic ガード外 | `src/lib.rs:351` | 101 |
| `polygon` が未検査で複製され、過大入力でメモリ消費する | `src/recognize/mod.rs:371-394`, `src/ruby.rs:145-152` | 108 |
| `estimated_request_bytes` に未検査乗算がある | `src/recognize/mod.rs:105-110` | 108 |
| ページ準備手順が 3 入口に重複し境界が歪んでいる | `src/detect/mod.rs:48-118` ほか | 107 |
| 2 認識経路で語彙エラー・前処理が二重管理 | `src/lib.rs:374-397,432-444` | 109 |

### 高速性

| 所見 | 根拠 | PBI |
|---|---|---|
| 認識のたびにページ全体をグレースケール変換（O(W×H)） | `src/recognize/mod.rs:590` | 100 |
| 推論ロジットを `to_vec()` で丸ごと複製 | `src/backend/mod.rs:202-238` | 103 |
| `plan_batches` のグループ探索が O(n²) | `src/recognize/mod.rs:212` | 106 |

### 省資源

| 所見 | 根拠 | PBI |
|---|---|---|
| 全ページグレースケール配列（最大約 134 MB）の一時確保 | `src/recognize/mod.rs:590` | 100 |
| 推論ロジットの二重バッファ | `src/backend/mod.rs:202-238` | 103 |
| letterbox 非整数倍率で全高 `horiz` f32 バッファ（最大約 100 MB） | `src/detect/letterbox.rs:167-203` | 105 |
| ページ間でメモリ予算が共有されない（concurrency × ページ作業領域） | `src/pages.rs:191-259` | 110 |
| 内部構造の同期箇所・テスト不足（保守コスト） | `plans/2026-12-16-1843-review-39a8241.md` | 111 |

## フェーズB: 候補 PBI 一覧

| PBI | 種別 | 規模 | 概要 | 依存 |
|---|---|---|---|---|
| PBI-100 | fix / 最適化 | M (3 SP) | RGB ページから行 crop を直接サンプリングし全ページグレー変換を廃止 | なし |
| PBI-101 | fix | S (1 SP) | モデル読み込みと warmup の panic を全経路で `OronoError` 化 | なし |
| PBI-102 | fix | S (1 SP) | `from_bytes` にも資産ごとのサイズ上限を適用 | なし |
| PBI-103 | fix / 最適化 | M (3 SP) | 推論ロジットの所有権を移譲し `to_vec` コピーを廃止 | なし |
| PBI-104 | fix / security | S (2 SP) | download の一時ファイル作成・キャッシュ先フォールバック・長ヘッダを安全化 | なし（PBI-53 とは非重複） |
| PBI-105 | fix / 最適化 | M (3 SP) | letterbox 面積平均リサイズを行ストリーミング化 | なし |
| PBI-106 | fix / 最適化 | S (1 SP) | `plan_batches` のグルーピングを線形化し初出順を保つ | なし |
| PBI-107 | fix / 内部構造 | S (2 SP) | `RgbPage` を中立モジュールへ移し検証済みページ生成を単一化 | PBI-100 と `src/recognize/` を共有（順次推奨） |
| PBI-108 | fix | S (2 SP) | `recognize_detected` の行入力検証と checked なメモリ見積もり | PBI-106 と `src/recognize/mod.rs` を共有（順次推奨） |
| PBI-109 | fix / 内部構造 | S (2 SP) | 認識前処理・語彙エラー処理を私有コアへ集約（順序契約維持） | PBI-107 と `src/lib.rs` を共有（順次推奨） |
| PBI-110 | backlog / 最適化 | L (5 SP) | エンジン横断のページメモリ予算 | PBI-100, 103, 105 の完了と計測後 |
| PBI-111 | backlog / 内部構造 | S (2 SP) | レビュー残務（到達不能 cfg 分岐・単一情報源・事前構築テスト） | なし（再開条件あり） |

## フェーズC: RICE 採点（全候補）

Reach は 1〜5 の相対指標、Impact は 3 / 2 / 1 / 0.5、Confidence は 0〜1、Effort は SP。
RICE スコア = (Reach × Impact × Confidence) / Effort。

| 順位 | PBI | RICE | Reach | Impact | Confidence | Effort (SP) | 根拠 |
|---:|---|---:|---:|---:|---:|---:|---|
| 1 | 100 | 3.00 | 5 | 2 | 0.90 | 3 | 全認識呼び出しの全画素走査と最大 134 MB バッファを削減。ビット一致で検証可能 |
| 2 | 101 | 2.70 | 3 | 1 | 0.90 | 1 | 1 SP で panic 経路の穴を閉じる。並列経路の既存方針を踏襲 |
| 3 | 102 | 1.90 | 2 | 1 | 0.95 | 1 | 既存定数を再利用する境界修正。テスト容易 |
| 4 | 103 | 1.87 | 4 | 2 | 0.70 | 3 | 全推論のピークメモリに効くが、内部 trait 変更と tract API 確認を伴う |
| 5 | 104 | 1.80 | 2 | 2 | 0.90 | 2 | download 利用時のみだがセキュリティ影響が明確で変更範囲が局所的 |
| 6 | 105 | 1.40 | 3 | 2 | 0.70 | 3 | 大画像の一時バッファ削減効果が大きいが、ビット一致の検証コストが中程度 |
| 7 | 106 | 1.35 | 3 | 0.5 | 0.90 | 1 | 通常ページでは効果が限定的。1 SP の純粋関数改善 |
| 8 | 107 | 1.20 | 3 | 1 | 0.80 | 2 | レビュー Medium 指摘の構造整理。既存順序テストで安全に進められる |
| 9 | 108 | 1.20 | 3 | 1 | 0.80 | 2 | 公開 API 経由で到達可能な堅牢性の穴。予算検証の拡張で閉じる |
| 10 | 109 | 1.05 | 3 | 1 | 0.70 | 2 | 重複解消の価値は保守性中心。2 経路の順序差を守る必要があり確信度は中程度 |
| 11 | 110 | 0.60 | 3 | 2 | 0.50 | 5 | 効果は大きいが、先行最適化の実測と予算設計・デッドロック検討が必要 |
| 12 | 111 | 0.35 | 2 | 0.5 | 0.70 | 2 | 現状実害が小さい構造的負債。再開条件待ちの backlog |

逸脱理由: なし（RICE 降順。107 と 108 は同点のため、ページ境界の整理を先に置く）。
実行順: **PBI-100 → 101 → 102 → 103 → 104 → 105 → 106 → 107 → 108 → 109 →（計測後）110 →（再開条件待ち）111**。
ファイル共有の注意: 100 / 106 / 107 / 108 は `src/recognize/`、107 / 109 は `src/lib.rs` と `src/recognize/` を触るため、並列実装時は排他を取るか順次着手すること。

## フェーズE: 実装結果

### Wave 1（2026-12-17）

- PBI-100: RGB 直接サンプリングへ移行し、全ページ `to_gray` を廃止。新旧参照実装のビット一致テストと統合テストを追加。PR #116（コミット `dda6726`）。計測は synthetic でページ中央値 -5.4%・認識中央値 -2.9%、127 行ページではノイズ内、出力一致 10/10（[計測記録](../docs/eval/2026-12-17-pbi100-103-105-measurements.md)）。
- PBI-101: 直列 `load_models` の panic を `BackendInit` に、`warmup` の recognizer panic を `Inference` に変換。両モード・非文字列 payload のテストを追加。PR #115（コミット `94bb644`）。
- PBI-102: `from_bytes` に資産ごとの 64 MiB / 8 MiB 上限を追加し、境界テストと公開 API テストを追加。PR #114（コミット `c2a9022`）。

### Wave 2（2026-12-17）

- PBI-103: `DetectorLogits` / `RecognizerOutput` / `LogitsBuffer` を導入し、tract の `TValue` を所有変換してフルコピーを廃止。形状・長さ検証とエラー文言を維持し、ort は 1 回コピー。予算式と保守的 2 倍計上の doc を更新。PR #119（コミット `13937f1`）。計測では出力一致 10/10、synthetic 認識中央値 -2.2%、ピーク RSS の差はノイズ内（[計測記録](../docs/eval/2026-12-17-pbi100-103-105-measurements.md)）。
- PBI-105: letterbox 非整数倍率ダウンスケールの全高 `horiz` バッファを廃止し、出力行が参照する元行のみを per-worker キャッシュで水平計算して合成。旧参照実装とのビット一致テストを追加。PR #118（コミット `dae1b07`）。3600×4800 の大画像で検出中央値 -6.2%・ピーク RSS -9.4%、出力一致 2/2（[計測記録](../docs/eval/2026-12-17-pbi100-103-105-measurements.md)）。

### 追加実装（2026-12-17・順次）

- PBI-107: `src/page.rs` を追加し、`MAX_INPUT_SIDE` / `MAX_INPUT_PIXELS` / `check_input_size` / `RgbPage` / 所有型 `PreparedPage` を中立モジュールへ集約。`PreparedPage::from_dynamic` と `from_rgb8` でサイズ上限・RGB 長を検証し、`detect_lines_on_page` / `recognize_lines_on_page` は再検証せず検証済みページを受け取る。3 入口のエラー順序と `to_rgb8` 1 回契約を維持し、境界テストを移行・追加。PR #124。

- PBI-108: `recognize_detected` の `validate_lines` に polygon 上限（1 行 16,384 頂点）と合計バイト上限（64 MiB、checked 演算）を追加し、ルビ除外・複製・0 寸法ページ早期 return でも複製前に拒否。`estimated_request_bytes` を飽和演算化し、極端入力の非 panic と `inflight_window` の clamp をテスト。PR #125。

- PBI-109: `OronoOcr::require_vocab` と私有コア `recognize_prepared` を追加し、検出済み入力の検証・ルビ除外・ページ準備を `recognize::prepare_recognition` / `prepare_detected_input` に集約。`recognize_shared` と `recognize_detected_shared` の既存エラー順序（空判定・語彙・サイズ検証）を維持し、語彙未ロード/上限超過/空行の順序回帰テストを追加。PR #126。

### Wave 3（2026-12-17）

- PBI-104: `.part` を `create_new` の排他作成（衝突時 16 回まで再試行）にし、`TempFileGuard` の所有パス限定、Unix 新規ディレクトリ 0700・一時ファイル 0600、共有 `env::temp_dir()` フォールバック廃止（`ORONO_CACHE_DIR` 案内の Download エラー）、`Location` 8 KiB 上限を実装。衝突・シンボリックリンク・パーミッション・境界テストを追加。PR #122（コミット `340070c`）。
- PBI-106: `plan_batches` のグループ探索を `HashMap` のインデックス引きに変更し、グループ初出順・メンバー順・mixed 判定・チャンク・予算・エラーを維持。旧 O(n²) 参照実装との 1,000 行一致テストを追加。PR #121（コミット `6ee339e`）。

## フェーズD: 共通検証ゲート

各 PBI 完了時に以下を実行する（feature を触る PBI では該当組み合わせを追加）:

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`
- `cargo test --doc`
- `cargo check --no-default-features`
- `cargo clippy --all-targets --features download -- -D warnings` / `cargo test --features download --lib` / `--test download_flow`
- `cargo check --features ort` / `cargo clippy --all-targets --features ort -- -D warnings`
- `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps`

実モデル e2e・ピーク RSS 計測（`tests/e2e_real_models.rs`、`docs/eval/` の計測基盤）はモデル配置可能な環境で実行し、結果を各 PBI / `docs/eval/` に記録する。

## フェーズE: 台帳送り・非重複の確認

- PBI-53（redirect の相対 Location 解決）: 既存 backlog を維持。PBI-104 は `Location` 長上限のみを扱う。
- PBI-61・62・87: 再開条件待ちの既存 backlog を維持。
- PBI-95（公開エラー型の構造化）: 既存 backlog を維持。PBI-101 / 108 / 109 は既存 variant を変えない。
- `src/download.rs` の SHA-256 16 進エンコード重複（`download.rs` / `manifest.rs`）: 2026-12-16 台帳送り済みの観察を維持し、今回は新規 PBI にしない。
- 計測結果に応じた `request_retained_bytes` の `logits × 2` 見直しは PBI-103 完了後の別 PBI 候補として保持する（現時点では未作成）。
