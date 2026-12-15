# PBI: `from_pretrained` のフォールバックを再取得で直る失敗だけに限定し、元のエラーを保持する

## ユーザーストーリー
`download` feature を使うライブラリ利用者として、キャッシュの読み込みに失敗したとき、ローカル環境の権限エラーや壊れた語彙ファイルを「ダウンロードが必要」と誤認してネットワークへ出ず、実際の原因をそのまま受け取りたい。現在 `from_pretrained` が `ModelBundle::from_dir` のすべての `Err(_)` をダウンロード契機にしているからだ。

## ビジネス価値
- オフライン環境・権限不足・破損ファイルで、本来の `OronoError::Io` や `InvalidVocab` がダウンロードエラーに置き換わることを防ぎ、原因を診断できるようにする。
- 再取得で解決しない失敗で不要なネットワーク通信とディスク走査を発生させない。
- 既存の成功パス（キャッシュ検証成功時はネットワークなし、欠損・ダイジェスト不一致時はダウンロード）を維持する。

## 優先度
- 順位: 4 / 10
- RICEスコア: 0.70（Reach=2 / Impact=1 / Confidence=70% / Effort=2 SP）
- 根拠: `download` feature 利用時のエラー診断性とオフライン挙動に効くが、対象は失敗経路に限られる。既存の variant 分類で実装でき、テストも純粋関数中心で書ける。

## BDD受け入れシナリオ

```gherkin
Scenario: 欠損またはダイジェスト不一致のキャッシュは再取得される
  Given キャッシュディレクトリに公式モデルの一部が欠けている、または内容が指定 SHA-256 と一致しない
  When from_pretrained を呼ぶ
  Then 公式アセットの取得が実行され、検証済みファイルでキャッシュが埋まった後にエンジンが初期化される

Scenario: ローカルの権限エラーはダウンロードせず元のエラーを返す
  Given キャッシュディレクトリのモデルファイルが読み取り不能（I/O エラー）である
  When from_pretrained を呼ぶ
  Then ダウンロード処理は呼ばず、操作とパスを含む元の OronoError::Io が返る

Scenario: 構造的に壊れた語彙はダウンロードせず元のエラーを返す
  Given キャッシュの vocab.json が展開不能または契約違反で InvalidVocab になる
  When キャッシュ検証が失敗する
  Then その失敗は再取得可能な失敗として扱われず、InvalidVocab がそのまま返る
```

## 受け入れ基準
- [x] `from_pretrained` の初回ロード失敗を判定する内部関数（例: `is_cache_recoverable_error(&OronoError) -> bool`）を導入し、`MissingModelFile` / `ChecksumMismatch` / `ModelFormat` のみを `true` とする
- [x] `Io`（権限・通常ファイル以外・サイズ超過など）と `InvalidVocab` はダウンロードを試みず、元の `OronoError` をそのまま返す
- [x] 再取得可能と判定された場合だけ `download::ensure_official_models` を呼び、その後の再ロードを行う。成功パスの二重読み込み挙動と既存のキャッシュ高速パスは維持する
- [x] 判定関数の単体テストですべての該当 variant と境界（`Io` の各 `ErrorKind`、`InvalidVocab`、再取得可能 3 種）を確認する
- [x] `cargo clippy --all-targets --features download -- -D warnings` / `cargo test --features download --lib` / `cargo test --features download --test download_flow` が通る
- [x] 公開 API は変更しない

## テスト戦略（t_wadaスタイル）

### 単体テスト（分類ロジック）
- `is_cache_recoverable_error` に `MissingModelFile`, `ChecksumMismatch`, `ModelFormat` を渡すと `true` になることを確認する。
- `Io { operation, path, source }`（`PermissionDenied`, `InvalidInput`, `InvalidData`, `Other`）と `InvalidVocab`, `InvalidConfig` などで `false` になることを確認する。
- 判定関数の境界に新しい variant が追加されたときにコンパイラの網羅性チェックで気付けるように、ワイルドカードに頼らない `match` で書く。

### 統合テスト
- 既存の `tests/download_flow.rs`（ローカルループバックサーバ）がそのまま通ることを確認する。
- `download` feature のテストから、`from_pretrained` の判定分岐が非再取得エラーでダウンロード関数を呼ばないことを確認する（必要なら内部テスト用に判定関数とロード処理を分離し、テストは判定関数＋分岐の単体テストで固定する）。

## 実装アプローチ
- **Red**: `is_cache_recoverable_error` の単体テストを追加し、未実装のためコンパイル失敗させる。`Io` と `InvalidVocab` が `false`、欠損・不一致・`ModelFormat` が `true` を期待する。
- **Green**: `src/lib.rs` の `from_pretrained` の `Err(_)` を判定関数に置き換える。
- **Refactor**: 分岐の意図（再取得で直る失敗のみダウンロード）をコメントに残し、`download` 未有効ビルドに影響しないよう `#[cfg(feature = "download")]` を整理する。

## 見積もり
2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。`PBI-95`（公開エラー型の構造化）と領域が近いが、本 PBI は現行 variant の分類だけで完結し、公開 API は変えない。
- 再取得可能の定義: `MissingModelFile`（ファイル不在）、`ChecksumMismatch`（内容不一致）、`ModelFormat`（空の ONNX など、キャッシュ破損で再取得可能）。それ以外はローカル環境・契約の問題としてそのまま返す。
- `ModelFormat` は現状 `check_onnx_not_empty` のみで生成される（`src/loader.rs:172-180`）。空ファイルの再取得は妥当。
- サイズ超過や通常ファイル以外は `OronoError::Io` で返るため、本 PBI では再取得せず元のエラーを返す。ダウンロード経由の上限チェック（`download.rs`）は別経路で維持される。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "from_pretrained\|ModelBundle::from_dir" -A20 -B5 src/lib.rs
grep -n "MissingModelFile\|ChecksumMismatch\|ModelFormat\|InvalidVocab\|OronoError::io" src/loader.rs src/manifest.rs src/vocab.rs
```

確認済み（2026-12-15）: `src/lib.rs:233-239` に `match ModelBundle::from_dir(&dir, true) { Ok(loaded) => loaded, Err(_) => { download::ensure_official_models(Some(dir.clone()))?; ModelBundle::from_dir(&dir, true)? } }` がある。`Err(_)` がエラー種別を問わずダウンロードへフォールバックしている。`src/loader.rs:124-145` で不正ファイル型・読み取り失敗は `OronoError::Io`、不在は `MissingModelFile`、`src/loader.rs:172-180` で空 ONNX は `ModelFormat`、`src/manifest.rs:75-90` でダイジェスト不一致は `ChecksumMismatch`、`src/vocab.rs:18-45` で `InvalidVocab` が返る。

### 実装手順
1. `src/lib.rs` または内部モジュールに `fn is_cache_recoverable_error(err: &OronoError) -> bool` を追加する（`#[cfg(feature = "download")]`）。
2. 判定関数の単体テストを追加する（`download` feature 有効時のみコンパイル）。
3. `from_pretrained` の `Err(err)` で `is_cache_recoverable_error(&err)` が `false` なら `return Err(err)`、`true` なら現行のダウンロード＋再ロードへ進むようにする。
4. `download` feature のテストと必須チェックを実行する。

### 落とし穴
- 判定関数の `match` にワイルドカードを使うと新しいエラー variant の分類漏れに気付けない。現行 variant を明示し、`#[non_exhaustive]` の同一クレート内 match はワイルドカードなしで書けることを確認する。
- `from_pretrained` の成功パスは `ModelBundle::from_dir(&dir, true)` を 1 回だけ呼ぶ。変更後もキャッシュが有効ならネットワークに触れないことを保証する。
- `config.validate()` と `ensure_runtime_compiled` はロード前に行われているため、設定エラーはこのフォールバックに入らない。順序を変えない。
- ダウンロード失敗時は現行どおり `OronoError::Download` を返す。元のローカルエラーを添えるかは別判断とし、本 PBI では再取得可能な失敗に対するフォールバックの挙動を変えない。

## Definition of Done
- [x] 全 BDD シナリオが自動テストで固定されパスする
- [x] 非再取得エラーでダウンロードが呼ばれず元のエラーが返る
- [x] 既存の `download_flow` テストとキャッシュ成功パスが通る
- [ ] コードレビュー完了
- [x] ドキュメント（必要なら rustdoc の `from_pretrained` 説明）更新済み
