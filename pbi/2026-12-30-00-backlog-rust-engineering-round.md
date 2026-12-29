# 2026-12-30 Rust エンジニアリング改善ラウンド（高速化・堅牢化）

基準 `main` `62148e6`（v0.2.8 相当）を高速性と堅牢性の観点で棚卸しし、公開 API と正常出力を変えずに適用した改善の記録です。

## 実施内容

| 観点 | 対象 | 内容 |
|---|---|---|
| 高速化 | `src/recognize/plan.rs` / `budget.rs` | inflight 予算で直列化される同一形状グループだけを、並列度ぶんのリクエストが収まるよう分割。すでに並列なグループと小さい混在長グループは従来構成を維持 |
| 高速化 | `src/recognize/ctc.rs` | softmax 確率計算で最大値との差が -28 未満の項を除外。省略総和は `8708 * exp(-28) < 6.1e-9` で、4 ULP 境界のテストで固定 |
| 高速化 | `src/recognize/rectify.rs` | RGB 双一次サンプリングに 4 近傍が画像内の内部画素向け高速経路を追加。参照実装とのビット一致テストを維持 |
| 高速化 | `src/recognize/mod.rs` | 検証と warp で行ジオメトリを 1 回だけ計算して共有 |
| 高速化・省資源 | `src/detect/pse.rs` | `seeded: Vec<bool>` を廃止し、ラベル配列の `-1` センチネルに統合 |
| 高速化 | `src/loader.rs` | ファイル読み込みの容量ヒントに `metadata.len()` を使用 |
| 省資源 | `src/ruby.rs` | 行ごとの `Vec<f32>` 2 本を固定配列に置換 |
| 堅牢化 | `src/detect/pse.rs` | 2 チャネル分の長さ計算を checked 演算にし、極端な寸法で panic させない |
| 堅牢化 | `src/detect/letterbox.rs` | 0 寸法・0 サイズの入力を除算前に `Inference` エラーで拒否 |
| 堅牢化 | `src/detect/rotated_quad.rs` | 空 polygon を panic させず外接矩形へフォールバック |
| 堅牢化 | `src/detect/contour.rs` | 歩数上限を saturating 演算に変更 |
| 堅牢化 | `src/recognize/mod.rs` | バッチ対象行の frame 数欠落を `unwrap_or(0)` で空文字にせず `Inference` エラー化 |
| 堅牢化 | `src/download.rs` | 資産単位のサイズ上限をダウンロード本文と `install_part` の既存ファイル検証にも適用（`vocab.json` は 8 MiB） |

## 検証

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`（340 passed, 28 ignored）
- `cargo test --doc`（6 passed）
- `cargo check --no-default-features`
- `cargo clippy --all-targets --features download -- -D warnings`
- `cargo test --features download --lib` / `--test download_flow`
- `cargo check --features ort` / `cargo clippy --all-targets --features ort -- -D warnings`
- `RUSTDOCFLAGS='-D warnings' cargo doc --no-deps`
- `eval_bench` の出力一致: 全 46 ページ（synthetic 10/10、long_lines/set 10/10、long_lines/set127_10 10/10、drill/kokugo 16/16）
- リリース比較（v0.2.8 との interleaved A/B、詳細は `docs/eval/2026-12-30-release-comparison-0.2.9.md`）:
  - long_lines/set127_10: ページ中央値 1102.8 → 565.7 ms（-48.7%）、認識中央値 865.1 → 328.0 ms（-62.1%）、ピーク RSS 495.2 → 405.5 MiB（-18.1%）
  - synthetic: ページ中央値 -0.5%、ピーク RSS -6.2%、出力一致 10/10
  - long_lines/set: ページ中央値 -1.6%、ピーク RSS -1.6%、出力一致 10/10
  - drill/kokugo（参考・1 ラウンド）: ページ中央値 -0.4%、ピーク RSS -6.2%、出力一致 16/16
- 最初の小粒な最適化群だけでは速度差が検出できなかったため、密なページのバッチ分割（並列実行）を追加してから再計測しました。
