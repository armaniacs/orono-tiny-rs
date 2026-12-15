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

5. crates.io へ publish する。事前に `cargo login` または環境変数 `CARGO_REGISTRY_TOKEN` を設定しておく。

   ```sh
   cargo publish --dry-run
   cargo publish
   ```

   publish 後に docs.rs の新バージョンのページが生成されたことを確認する。
6. タグ `vX.Y.Z` を作成し、`github.com/armaniacs/orono-tiny-rs` へ push する。
7. GitHub Release をタグ `vX.Y.Z` で作成し、`CHANGELOG.md` の該当バージョンの内容を本文に使う。
