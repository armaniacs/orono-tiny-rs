# PBI: 初回公開準備（`github.com/armaniacs/orono-tiny-rs`）と `pdfukei` 連携ガイド

## ユーザーストーリー

`pdfukei` メンテナおよび外部の Rust 利用者として、ドキュメント・ライセンス帰属・パッケージ検証・`pdfukei` アダプタ実装ガイドが整った v0.1.0 リリースを使いたい、なぜなら安全かつ迷わず `orono-tiny` を依存に追加し、任意 feature 経由で `OcrBackend` に組み込みたいから

## ビジネス価値

- `github.com/armaniacs/orono-tiny-rs` として外部公開可能な品質（法的帰属・セキュリティ衛生・API ドキュメント・パッケージング検証）を担保し、`pdfukei` 側のアダプタ実装をすぐ開始できる状態にする
- 測定方法: `cargo package --list` に不要ファイル・秘密情報・モデル重みが一切含まれず、`cargo doc --no-deps` が警告ゼロで通り、`pdfukei` アダプタのコンパイル可能なサンプルコードが検証済みであること

## BDD受け入れシナリオ

```gherkin
Scenario: パブリック公開・パッケージング検証が警告・秘匿混入ゼロで通る
  Given 全主要機能（PBI-001〜008）が完了し、README・CHANGELOG・NOTICE・API doc が更新されている
  When `cargo doc --no-deps` と `cargo package --list --allow-dirty` を実行する
  Then rustdoc のリンク切れや警告がゼロで完了する
  And パッケージ内容に `.onnx`、`.pdf`、`eval-local/`、`skills/` 等の不要・機密ファイルが含まれず、`LICENSE-MIT`、`LICENSE-APACHE`、`NOTICE`、`README.md` が含まれている

Scenario: `pdfukei` 側 `OcrBackend` トレイトへの薄いアダプタ実装例がそのままコンパイルできる
  Given `pdfukei` の `OcrBackend` / `OcrRawLine` 境界に対応するアダプタ実装ガイドとコンパイル確認用サンプルがある
  When ガイド内のサンプルコードを `cargo test --doc`（または `examples/pdfukei_adapter.rs`）で検証する
  Then コンパイルおよびモックテストがエラーなく通過する
```

## 受け入れ基準

- [x] `README.md` が最終的なランタイム構成・feature 一覧・実測ベンチマークサマリ・モデル取得方法・制限事項・ライセンス/帰属へ更新されている
- [x] `CHANGELOG.md`（Keep a Changelog 形式）が v0.1.0 用に作成されている
- [x] `docs/pdfukei-integration.md` および `examples/pdfukei_adapter.rs` に `pdfukei` の `OcrBackend` へ接続する最小アダプタ実装例（`f32` → `f64` 変換・`warmup_once` 対応・任意 Cargo feature 配線）があり、ビルド・テスト検証されている
- [x] `cargo doc --no-deps`（`RUSTDOCFLAGS="-D warnings"`）が警告ゼロで通る
- [x] `cargo package --list` にモデルバイナリ・評価画像・個人データ・`skills/` が含まれない（`Cargo.toml` の `exclude` で明示制御、CI でも自動検証）
- [x] `NOTICE`・`LICENSE-MIT`・`LICENSE-APACHE` が上流参照および採用依存クレートと矛盾しない（`cargo metadata` ライセンス監査完了）

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- `cargo test --doc` および `examples/pdfukei_adapter.rs` のビルド・実行テストで、公開ドキュメント記載のコード例と `pdfukei` アダプタ変換が壊れていないことを検証する

### 統合テスト

- `pdfukei` 互換 `OcrRawLine` 変換アダプタで、縦書き・横書き行の `text`、`confidence`、`quad`、`polygon` が欠落・精度劣化なくマッピングされることを検証する

### 単体テスト

- `TextLine` → `OcrRawLine` 相当構造体の境界値変換テスト（空 `polygon`、極端座標、`confidence` 0.0 / 1.0）

## 実装アプローチ

- **Outside-In**: まずドキュメント内の doctest と `examples/pdfukei_adapter.rs` のテストを書き（Red）、ガイド・CHANGELOG・`Cargo.toml` パッケージ設定を整えて全チェックをグリーンにする
- **Red-Green-Refactor**: `RUSTDOCFLAGS="-D warnings"` と `cargo package --list` を CI へ組み込み、将来の退行を自動防止する
- **リファクタリング**: 公開 API の再エクスポート経路を見直し、不要な `pub` 露出を削る

## 見積もり

3 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: PBI-006、PBI-008 完了後に着手
- テスタビリティ: `pdfukei` 本体に依存せず、`examples/pdfukei_adapter.rs` 内に `OcrBackend` / `OcrRawLine` 相当の最小ローカル定義を置いて独立にコンパイル・テスト検証する
- 非機能要件: `Cargo.toml` で `include` または `exclude` を明示し、誤って `pbi/` やローカル一時ファイルがパッケージに混入しないようにする

## 実装者向け注記

### 現状コードの確認

```sh
ls -la
cat Cargo.toml
cat NOTICE
```

### 実装手順

1. `examples/pdfukei_adapter.rs` に `OcrBackend` / `OcrRawLine` 変換テストとサンプルを書く（Red → Green）。
2. `docs/pdfukei-integration.md` と `CHANGELOG.md` を作成し、`README.md` を最新の機能・実測値で更新する。
3. `Cargo.toml` のメタデータ（`description`, `keywords`, `categories`, `readme`, `exclude`）を整え、`RUSTDOCFLAGS="-D warnings" cargo doc --no-deps`・`cargo test --doc`・`cargo package --list` を実行確認する。
4. 依存クレートのライセンス一覧を確認（例: `cargo metadata` または `cargo deny`）し、商用利用に支障のあるライセンスが含まれないことを確認する。
5. 最終チェック完了後、ユーザーの明示承認を得て `github.com/armaniacs/orono-tiny-rs` への公開・v0.1.0 タグ作成を行う。

### 落とし穴

- `pdfukei` は `OcrBackend` の `warmup_once(&mut self, width: u32, height: u32)` に画像寸法を渡すが、Koume は常に `1024x1024` 固定入力である。アダプタ側で `width`/`height` を無視しつつ初回のみ `orono.warmup()` を呼ぶよう明記すること。
- `crates.io` のパッケージサイズ上限は 10 MiB。テスト用合成画像やフィクスチャが大きくなりすぎた場合は `Cargo.toml` の `exclude` でパッケージ外にするか、軽量 JSON/最小 PNG に抑えること。

## Definition of Done

- [x] 全 BDD シナリオが自動テスト・検証コマンドとしてパスする
- [x] `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps` と `cargo test --doc` が警告ゼロで通る
- [x] `cargo package --list` とライセンス監査で問題ゼロを確認済み
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`README.md`・`CHANGELOG.md`・`pbi/README.md` 更新）
