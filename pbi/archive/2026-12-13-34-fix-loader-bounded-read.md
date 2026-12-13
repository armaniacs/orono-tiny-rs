# PBI: from_dir のファイル読み込み上限化と通常ファイル検証

## ユーザーストーリー
ライブラリ利用者として、モデルディレクトリに巨大ファイルや FIFO が置かれていても `from_dir` が OOM・hang せず Err を返してほしい、なぜなら共有ディレクトリや不正なパスを渡されても安全に失敗してほしいから

## ビジネス価値
SHA-256 検証前の無制限 `fs::read`（4 ファイル）を排除する。測定: 4TB sparse file・FIFO・symlink で abort/hang せず Err。

## BDD受け入れシナリオ

```gherkin
Scenario: 正規のモデルディレクトリは従来どおり読み込める
  Given 4 つの正しいモデルファイルを含むディレクトリ
  When  from_dir を呼ぶ
  Then  ModelBundle が返る

Scenario: 期待サイズを大きく超えるファイルは読む前に拒否される
  Given model ファイルが上限の 10 倍の sparse file
  When  from_dir を呼ぶ
  Then  内容を読む前に OronoError が返る

Scenario: 通常ファイルでないパスは拒否される
  Given model のパスが FIFO
  When  from_dir を呼ぶ
  Then  open でブロックせず OronoError が返る
```

## 受け入れ基準
- [x] 読み込み前に `metadata` で通常ファイルかつサイズ上限内であることを検査
- [x] `take(limit + 1)` 等で読み込み自体にも上限を課す（TOCTOU 対策）
- [x] FIFO で hang しない（open 前に検査、または非ブロッキング）
- [x] symlink の扱い（追従可否）を決めて文書化

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 上限超過ファイルを置いた tempdir で `OronoOcr::from_dir` が Err

### 統合テスト
- `loader` が各ファイルの種別・サイズエラーを区別して返す

### 単体テスト
- サイズ上限境界（上限 / 上限+1）
- FIFO（unix 限定 `#[cfg(unix)]`）、ディレクトリ、symlink

## 実装アプローチ
- Outside-In。Red → Green → Refactor

## 見積もり
3 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし
- テスタビリティ: `mkfifo` は unix のみ。sparse file は `set_len`
- 非機能要件: 既定ビルドは純 Rust（libc 追加は避け `std::os::unix` で足りるか確認）

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "fs::read" src/loader.rs
```
フェーズ0確認済み: サイズ・種別検査は未実装。

### 実装手順
1. sparse file / FIFO の Err 期待テスト（Red）
2. 各ファイルの期待最大サイズ定数を `manifest.rs` 付近に定義
3. 読み込みヘルパーに集約

### 落とし穴
- INT8 モデルは約 22MB。上限は将来のモデル更新余地を持たせる
- Windows では FIFO テストをスキップする

## DoD 確認メモ（2026-12-14）

- リファクタリング: 読み込みを `read_required_file` / `read_capped` / `size_limit_error` に集約し、reader を注入できる `from_dir_with_reader` にした（`src/loader.rs`）。

## Definition of Done
- [x] 全BDDシナリオが自動テストとしてパスする
- [x] E2E/統合/単体のテストが揃っている
- [x] コードレビュー完了
- [x] リファクタリング完了
- [x] rustdoc 更新済み
