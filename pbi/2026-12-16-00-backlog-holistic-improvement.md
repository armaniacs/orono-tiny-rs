# 大局的コード改善ラウンド（2026-12-16）

`holistic-code-review` の4観点（DRY / SoC / 拡張性 / 堅牢性・リソース）で現行コード（基準 `main` `6b5c01a`）を再レビューし、
改善候補を RICE で採点して実装まで閉じたラウンドの台帳。

## フェーズ0: 環境適合

- 検証コマンド:
  - 型検査: `cargo check --no-default-features`、`cargo check --features ort`
  - lint / format: `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo clippy --all-targets --features download -- -D warnings`、`cargo clippy --all-targets --features ort -- -D warnings`
  - テスト: `cargo test`、`cargo test --doc`、`cargo test --example pdfukei_adapter`、`cargo test --features download --lib`、`cargo test --features download --test download_flow`、`cargo test --features ort --lib pages::`、`cargo test --features ort --lib backend::`
  - ビルド: `cargo doc --no-deps`（`RUSTDOCFLAGS=-D warnings`）、`cargo build --release --example eval_bench`
- PBI 運用: `pbi/README.md` を台帳、`pbi/archive/` をアーカイブ先とする既存慣習に従う。
- 全体把握ツール: graphify 等のグラフは未配置。ソースの grep / Read で確認。
- 継続ラウンドの既存バックログ: PBI-53・61・62・87・95 はすべて再開条件待ちの backlog のため、今回の新規候補には含めずそのまま保持する。
- DoD 反映漏れ棚卸し: `pbi/` 直下の既存ファイルを `git log` と実コードで確認。PBI-62 は調査完了で実装なし、PBI-61 は前提不成立で未実装、PBI-53 / 87 / 95 は未着手であり、新規候補と混同すべき実装済み未反映 PBI は検出されなかった。
- アーカイブ重複: `pbi/` と `pbi/archive/` の同名ファイル重複なし。

## フェーズA: 大局的レビュー（改善テーマ TOP 3）

### テーマ 1: ページ画像の RGB 変換が検出・認識の2段階で二重に行われている

- **影響**: `OronoOcr::recognize_shared` は `detect_shared` と `recognize_detected_shared` を順に呼ぶが、
  両者がそれぞれ `image.to_rgb8()` を実行し、さらに認識側でグレースケール化する。最大 134 Mpixel の入力では
  RGB8 のフルページ複製（約 403 MB）を余分に1回作る。通常のページでも1回分の変換・確保が無駄になる。
- **該当箇所**: `src/lib.rs:374-377`（`recognize_shared` が2段階呼び出し）、
  `src/detect/mod.rs:60`（検出側の `to_rgb8`）、`src/recognize/mod.rs:527`（認識側の `to_rgb8` → `to_gray`）。
- **改善案**: ページを表す内部型 `RgbPage` を用意し、`recognize_shared` で上限検証と `to_rgb8` を1回だけ行い、
  検出と認識に同じ RGB バッファを渡す。単独 API（`detect` / `recognize_detected`）は従来どおり1回変換する。

### テーマ 2: ランタイムのコンパイル可否・オプション対応が複数箇所の `match` / `cfg` に分散している

- **影響**: `RuntimeKind` ごとの feature 有効判定が `src/lib.rs` と `src/backend/mod.rs` に、
  設定オプションの可否が `src/config.rs` に別々に書かれている。ランタイムを追加・変更するたびに
  3〜4 箇所を更新し、エラー条件やメッセージがずれるリスクがある。
- **該当箇所**: `src/config.rs:264-286`（`intra_threads` / `plan_cache_capacity` / `detector_threads` の可否）、
  `src/lib.rs:426-448`（`ensure_runtime_compiled`）、
  `src/backend/mod.rs:279-318`（`create_backend` の feature 分岐）。
- **改善案**: `RuntimeKind::capabilities()` が `RuntimeCapabilities { compiled, intra_threads, plan_cache_capacity, detector_threads }`
  を返す単一の情報源を `src/types.rs` に置き、設定検証・コンパイル判定・バックエンド生成の入口がそれを使う。

### テーマ 3: tract の plan 事前構築がキャッシュの「残り容量」ではなく「総容量」で切り詰めている

- **影響**: `prebuild_missing_plans` は `missing.truncate(self.plan_cache_capacity)` としているため、
  キャッシュが一部埋まっている状態では、空き容量を超える plan を並列構築して挿入し得る。
  その結果、同じ呼び出しで使う既存 plan を LRU で追い出し、直後の直列経路で再構築する無駄が生じる。
  コメントの「building them here would evict plans this same call still needs」という不変条件と実装が一致していない。
- **該当箇所**: `src/backend/tract.rs:353-395`（`prebuild_missing_plans`、特に 374 行目の `missing.truncate(self.plan_cache_capacity)`）。
- **改善案**: `capacity.saturating_sub(cache.len())` を空きスロット数として切り詰め、
  `BoundedCache::len` を本番でも使えるようにして境界テストを追加する。

## フェーズB: 候補の列挙

| PBI | 種別 | 規模 | 概要 | 依存 |
|---|---|---|---|---|
| PBI-97 | fix / 内部リファクタ | M (3 SP) | ページ画像の RGB 変換を検出・認識で1回に共有する | なし（PBI-98 と `src/lib.rs` を共有するため PBI-97 → PBI-98 の順） |
| PBI-98 | fix / 内部リファクタ | S (2 SP) | `RuntimeKind::capabilities()` にランタイム能力を集約する | PBI-97（同一ファイル `src/lib.rs`） |
| PBI-99 | fix | S (1 SP) | plan 事前構築をキャッシュ残り容量の範囲に収める | なし |

台帳送り（今回は着手しない観察）:

- モデル資産のファイル名・上限・checksum が `manifest.rs` / `loader.rs` / `types.rs` に4回展開されている
  （再検討トリガー: 資産セットの追加・変更時）。現在の4資産は固定で、追加予定がないため YAGNI として保留。
- `examples/runtime_spike.rs` が語彙・CTC・出力ステップ計算の内部実装を独自に持つ
  （再検討トリガー: Phase 0 spike を再実行する時）。現行ライブラリ API の検証には `examples/eval_bench` を使うため保留。
- `download.rs` と `manifest.rs` の SHA-256 16進エンコード重複（再検討トリガー: ハッシュ処理の仕様変更時）。
  現状は出力同一性テストで守られており、単独では実害が小さいため保留。

## フェーズC: RICE 採点（全候補）

| 順位 | PBI | RICE | Reach | Impact | Confidence | Effort (SP) | 依存 | 根拠 |
|---:|---|---:|---:|---:|---:|---:|---|---|
| 1 | 99 | 2.70 | 3 | 1 | 0.9 | 1 | なし | 実装の不変条件違反で、修正が1ファイル・1関数に閉じる |
| 2 | 97 | 1.33 | 5 | 1 | 0.8 | 3 | なし | 全 `recognize` 呼び出しのフルページ変換を1回減らす。出力不変でテスト可能 |
| 3 | 98 | 1.20 | 3 | 1 | 0.8 | 2 | 97 | ランタイム追加・変更時の変更点を減らす。既存挙動は不変 |

逸脱理由: なし（RICE 降順。97 → 98 は RICE 順でもあり、ファイル共有のための直列化とも一致）。
実行順: **PBI-99 → PBI-97 → PBI-98**。

## フェーズE: 実装結果

- PBI-99: `BoundedCache::len` を本番利用可能にし、`prebuild_slots(cached, capacity)` で残り容量だけを事前構築に使うよう修正。
  境界表テストを追加。
- PBI-97: `detect::RgbPage` と `detect_lines_on_rgb` / `recognize_lines_on_rgb` を追加し、`OronoOcr::recognize_shared` で
  `to_rgb8()` を1回だけ実行。`recognize_shared` と2段階 API の出力一致テストを追加。
- PBI-98: `RuntimeCapabilities` と `RuntimeKind::capabilities()` を追加し、`OronoConfig::validate`・
  `ensure_runtime_compiled`・`create_backend` の前提判定を集約。全 feature 組み合わせで既存挙動を維持。

## フェーズF: 検証

最終ゲート（すべて成功、各 PBI の詳細はアーカイブ済み PBI を参照）:

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`（283 passed, 27 ignored）
- `cargo test --doc`
- `cargo test --example pdfukei_adapter`
- `cargo check --no-default-features`
- `cargo clippy --all-targets --features download -- -D warnings`
- `cargo test --features download --lib` / `cargo test --features download --test download_flow`
- `cargo check --features ort` / `cargo clippy --all-targets --features ort -- -D warnings`
- `cargo test --features ort --lib pages::` / `--lib backend::`
- `cargo check --no-default-features --features ort`
- `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps`

ユーザー作業: なし。
