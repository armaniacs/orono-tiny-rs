# リリース手順

1. `Cargo.toml` の `version` を更新する。
2. `CHANGELOG.md` の `[Unreleased]` を新しいバージョンの見出しへ移す。
3. `README.md` のバージョン表記（冒頭の `vX.Y.Z` とステータス行）を `Cargo.toml` と揃える。ステータス行の完了 PBI 数は `pbi/README.md` の台帳と一致させる。
4. ローカル検証を実行する。

   ```sh
   cargo fmt --all -- --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   cargo test --doc
   cargo doc --no-deps
   ```

5. リリース前に基準バージョンとの速度・精度比較を実施し、結果を `docs/eval/` に記録する。
   - 基準と計測条件・再現手順は [基準比較（2026-12-16）](eval/2026-12-16-release-baseline-comparison.md) を参照する。
   - 少なくとも直前のリリースタグと変更後のビルドを同じ環境・同じデータで `scripts/bench_ab.py` により
     interleaved A/B し、ロード時間・ページ中央値・p95・検出/認識中央値・ピーク RSS・CER・出力一致を確認する。
   - 標準データセットは `eval-local/synthetic`、`eval-local/long_lines/set`、`eval-local/long_lines/set127_10`。
     `eval-local/drill/kokugo` は正解がダミーのため出力一致のみ確認し CER には使わない。
   - 結果は `docs/eval/YYYY-MM-DD-release-comparison.md` に残し、出力一致・CER の退行がないことを確認する。

6. crates.io へ publish する。事前に `cargo login` または環境変数 `CARGO_REGISTRY_TOKEN` を設定しておく。

   ```sh
   cargo publish --dry-run
   cargo publish
   ```

   publish 後に docs.rs の新バージョンのページが生成されたことを確認する。
7. タグ `vX.Y.Z` を作成し、`github.com/armaniacs/orono-tiny-rs` へ push する。
8. GitHub Release をタグ `vX.Y.Z` で作成し、`CHANGELOG.md` の該当バージョンの内容を本文に使う。
