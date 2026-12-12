# PBI: オフラインモデルローダと SHA-256 検証・語彙パーサ

## ユーザーストーリー

オフライン環境で `orono-tiny` を組み込む開発者として、ローカルディレクトリまたはメモリ上のバイト列からモデル 4 点と語彙を安全に読み込みたい、なぜならネットワーク接続なしで動作させつつ、破損・改ざん・誤配置ファイルを起動時に確実に検出したいから

## ビジネス価値

- ネットワーク依存ゼロで完全に再現可能なオフラインモデルロードと整合性検証を実現できる
- 測定方法: 正常 4 ファイルでのロード成功、欠損・改ざん・不正 `vocab.json` での明確なエラー返却が自動テストで 100% 検証されること

## BDD受け入れシナリオ

```gherkin
Scenario: 正常なモデルディレクトリから 4 ファイルと語彙を読み込める
  Given 必須 4 ファイル（`koume_int8_light.onnx`、`kibinago_v_int8.onnx`、`kibinago_h_int8.onnx`、`vocab.json`）が配置されたディレクトリがある
  When `verify_sha256` を有効にしてモデルバンドルを読み込む
  Then 全 4 ファイルの SHA-256 が公式固定ダイジェストと照合される
  And 語彙が 8,708 エントリ（index 0 が空文字列の CTC blank）として読み込まれる

Scenario: ファイルの SHA-256 が一致しない場合にロードを拒否する
  Given 必須ファイルのうち 1 つが 1 バイト改変されたディレクトリがある
  When `verify_sha256 = true` でモデルバンドルを読み込む
  Then ロードは失敗し、対象ファイル名と期待・実測ハッシュを含む `OronoError::ChecksumMismatch` が返る

Scenario: カスタムモデル用に SHA-256 検証を無効化して読み込める
  Given 独自変換したモデルファイルと妥当な `vocab.json`（8,708 エントリ、index 0 が `""`）がある
  When `verify_sha256 = false` でモデルバンドルを読み込む
  Then チェックサム照合はスキップされ、語彙契約検証のみ通過してロードが成功する
```

## 受け入れ基準

- [x] 公式 `manifest.json` の 4 ファイル名と SHA-256 ダイジェストが定数としてピン留めされている
- [x] `from_dir` と `from_bytes` の両方で同一の検証ロジック（SHA-256 + `vocab.json` 契約検証）が通る
- [x] `vocab.json` が 8,708 エントリでない、`vocab[0] != ""`、または index 1 以降に空文字が含まれる場合は `OronoError::InvalidVocab` を返す
- [x] ファイル欠損時は欠損パスを含む `OronoError::Io` または `OronoError::MissingModelFile` を返す
- [x] 依存は純 Rust のみ（例: `sha2`、`serde_json`）で構成されている

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 一時ディレクトリへテスト用バンドルを配置して `ModelBundle::from_dir` を呼び、読み込み・検証・エラー変換を一気通貫で検証する

### 統合テスト

- `from_dir` と `from_bytes` が正常系・欠損・SHA-256 不一致・`verify_sha256 = false` の全パターンで同一の振る舞いをすることを検証する

### 単体テスト

- SHA-256 計算（空バイト列・既知テストベクタ・1 バイト改変検知）
- `Vocab::from_json_bytes` の正常系（8,708 エントリ、サロゲートペア相当の U+20000 番台漢字を含む UTF-8）
- `Vocab` の境界値・異常系（JSON 構文エラー、8,707 件、8,709 件、`vocab[0] == "a"`、`vocab[1] == ""`）

## 実装アプローチ

- **Outside-In**: まず一時ディレクトリを使った統合テスト（正常・欠損・改ざん・スキップ）を書き、次に SHA-256 検証器と `Vocab` パーサの単体テスト・実装を進める
- **Red-Green-Refactor**: 小さな責務（`manifest.rs`、`vocab.rs`、`loader.rs`）ごとに TDD を回す
- **リファクタリング**: 定数定義とエラーメッセージの重複を取り除く

## 見積もり

3 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: PBI-001 完了後に着手（PBI-002・004 と並列可能）
- テスタビリティ: 既知のテストデータに対しては期待 SHA-256 テーブルを差し替え可能な内部ヘルパを用意し、22 MB の実モデルなしで全検証パスを高速テストする
- 非機能要件: `manifest.json` からの動的読み込みに頼りすぎず、セキュリティ上「期待ハッシュはクレート内ピン留め」を正とする

## 実装者向け注記

### 現状コードの確認

```sh
grep -rn "ModelBytes\|verify_sha256\|ChecksumMismatch" src/
```

### 実装手順

1. `tests/model_loader.rs` に BDD 3 シナリオに対応する統合テストを記述する（Red）。
2. `src/manifest.rs` に公式 4 ファイル名と SHA-256 定数（設計書セクション 2.2 記載の値）および `verify_digest` 関数を実装する。
3. `src/vocab.rs` に `Vocab` 型（`Vec<String>`、長さ 8,708、`vocab[0] == ""`、1 以降非空を検証）を実装する。
4. `src/loader.rs` で `from_dir` / `from_bytes` の共通読み込みパイプラインを実装し、`OronoOcr` へ接続する（Green → Refactor）。

### 落とし穴

- `vocab.json` には U+20000 番台の漢字（`𡸴` 等、UTF-8 4 バイト文字）が含まれる。文字長ではなく Rust の `String` / `&str` として扱い、UTF-16 前提の仮定を持ち込まないこと。
- 大容量 ONNX（約 10 MB）を `from_dir` で読む際、チェックサム検証とロードで二度読み込みせず、一度メモリに読んだ `Vec<u8>` を検証してからバックエンドへ渡すこと。

## Definition of Done

- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] `cargo fmt` / `cargo clippy` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
