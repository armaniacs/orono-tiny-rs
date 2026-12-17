# PBI: download の一時ファイル作成とキャッシュディレクトリを安全化する

## ユーザーストーリー
`download` feature を使う開発者・運用者として、共有キャッシュ領域や既存ファイルがある環境でも、モデルダウンロードが意図しないファイルの上書き・追従をせず、安全なパーミッションで行われてほしい。現在 `.part` を `File::create` で開き、ホームディレクトリ等が取れない場合は共有 `/tmp` へフォールバックするため、ローカルの別ユーザーによる先回り作成やシンボリックリンクの影響を受け得るからだ。

## ビジネス価値
- 同一マシンの別ユーザーや既存の残骸があっても、`.part` が既存ファイル・シンボリックリンクを上書き・追従しない。
- 信頼できるキャッシュ先が決まらない場合に共有一時ディレクトリへ黙って書き込まず、明示的に失敗して `ORONO_CACHE_DIR` の設定を促す。
- 新規作成するキャッシュディレクトリと一時ファイルを所有者限定パーミッションにする（Unix）。
- 既存の SHA-256 検証・アトミック rename・リダイレクトポリシーは維持する。

## 優先度
- 順位: 5 / 12
- RICEスコア: 1.80（Reach=2 / Impact=2 / Confidence=0.9 / Effort=2 SP）
- 根拠: `download` 利用時のみだがセキュリティ影響が明確で、変更範囲が `src/download.rs` に閉じる。共有 `/tmp` フォールバックは Linux 環境で実害があり得る。

## BDD受け入れシナリオ

```gherkin
Scenario: 一時ファイル名が既存ファイルやシンボリックリンクと衝突しても上書きしない
  Given キャッシュディレクトリに、生成予定の .part パスと同じ名前のシンボリックリンクがある
  When ダウンロードが一時ファイルを作成する
  Then 既存リンク・リンク先は変更されず、別の一意な名前で作成される

Scenario: キャッシュ先を決定できないときは共有一時ディレクトリへ書かず失敗する
  Given 明示引数・ORONO_CACHE_DIR・プラットフォーム標準キャッシュディレクトリのいずれも利用できない
  When from_pretrained を実行する
  Then 共有 /tmp へ書き込まず、ORONO_CACHE_DIR を設定するよう案内する Download エラーが返る

Scenario: 新規作成するキャッシュと一時ファイルは所有者限定である
  Given Unix 環境で新しいキャッシュディレクトリにダウンロードする
  When ディレクトリと .part ファイルを作成する
  Then ディレクトリは 0700、一時ファイルは 0600 で作成される

Scenario: 正常なダウンロードと既存キャッシュの高速パスは変わらない
  Given 正当なモデルを返すテストサーバーがある
  When ダウンロードと再実行を行う
  Then SHA-256 検証・アトミック配置が従来どおり成功し、2 回目はネットワークへ接続しない
```

## 受け入れ基準
- [ ] `.part` ファイル作成を `OpenOptions::new().write(true).create_new(true)`（または同等の排他作成）にし、既存パスとの衝突時は別名で再試行する。シンボリックリンクを追従・上書きしない
- [ ] `.part` の作成失敗時に既存ファイルを削除しない（RAII ガードの Drop が他人のファイルを消さないよう、自分が作成したパスだけを対象にする）
- [ ] Unix では新規作成するキャッシュディレクトリを 0700、一時ファイルを 0600 にする（既存ディレクトリのパーミッションは変更しない）
- [ ] `resolve_cache_dir` は共有 `env::temp_dir()` へフォールバックせず、キャッシュ先が決定できない場合は `OronoError::Download` を返す（`from_pretrained` / `ensure_official_models` の `Result` 伝播を更新）
- [ ] `ORONO_CACHE_DIR` の優先順位、空文字フォールバック、明示引数優先の既存テストを維持・更新する
- [ ] リダイレクト先 `Location` ヘッダの長さにも上限（例: 8 KiB）を設け、異常に長いヘッダを拒否する（既存 `MAX_REDIRECTS` 等の制限と整合）
- [ ] 相対 `Location` の RFC 3986 解決は既存 PBI-53 の担当とし、この PBI では扱わない
- [ ] 既存の `download_flow` 統合テスト・セキュリティ関連テストが通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- `tests/download_flow.rs` の MockServer 統合テストで、正常ダウンロード・再実行時キャッシュ高速パス・改ざん検出・失敗時 `.part` 削除が従来どおり動くことを確認する。
- キャッシュ先未決定時に `from_pretrained` がネットワークへ接続せず Download エラーを返すことをテストする（環境変数を注入可能な内部関数経由）。

### 統合テスト
- 既存ファイル/シンボリックリンクが `.part` 名と衝突する状況を再現し、リンク先が変更されずダウンロードが完了することを確認する。
- Unix で新規ディレクトリ・ファイルのパーミッションを `std::os::unix::fs::PermissionsExt` で確認する。

### 単体テスト
- `temp_part_path` と作成処理を分離または注入可能にし、衝突時にリトライすることを確認する。
- `resolve_cache_dir_with` の優先順位表テストを `Result` 戻り値に合わせて更新し、フォールバック不可ケースを追加する。
- `Location` 長上限の境界テスト（上限ちょうど / 上限 +1）を追加する。

## 実装アプローチ
- **Red**: 衝突時非上書き、フォールバック拒否、パーミッションのテストを先に追加して失敗を確認する。
- **Green**: 排他作成＋リトライ、`resolve_cache_dir` の `Result` 化、Unix パーミッション設定、Location 長検査を実装する。
- **Refactor**: `.part` 作成・後始末の責務を整理し、既存コメント（TOCTOU・rename）を更新する。

## 見積もり
2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。`download` feature のみの変更。
- 純 Rust 制約を維持する。Unix のパーミッション設定は `std::os::unix::fs::{DirBuilderExt, OpenOptionsExt}` で行い、`libc` を追加しない。
- Windows では `create_new` と rename の既存分岐を維持し、Unix 固有テストは `#[cfg(unix)]` にする。
- 既存の `TempFileGuard` は「自分が作成したパス」だけを削除する。`create_new` に失敗したパスをガードに渡さない。
- セキュリティ上の目的は秘匿性ではなく、ローカル共有領域でのファイル改ざん・任意ファイル上書き防止。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "File::create\|temp_part_path\|TempFileGuard\|resolve_cache_dir\|env::temp_dir" src/download.rs
grep -n "resolve_cache_dir" src/download.rs src/lib.rs
```

確認済み（2026-12-17）: 未実装。
- `src/download.rs:424-432` で `temp_part_path` を作り、`File::create(&part_path)` で開いている。`File::create` は既存ファイルを truncate し、シンボリックリンクを追従する。
- `src/download.rs:44-58` の `TempFileGuard` は Drop で `fs::remove_file(&self.path)` を無条件に呼ぶ。
- `src/download.rs:88` の `resolve_cache_dir_with` は `platform_cache_base.unwrap_or_else(env::temp_dir)` でホーム等がない場合に共有 temp へフォールバックする。
- `src/download.rs:363-400` の `fetch_following_redirects` は `Location` ヘッダの長さを検査せず `resolve_redirect` に渡す。
- `src/download.rs:63-71` / `:173-178` が `resolve_cache_dir` の呼び出し元（`src/lib.rs` の `from_pretrained` も使用）。

### 実装手順
1. 衝突時非上書き・フォールバック拒否・パーミッション・Location 長のテストを追加する（Red）。
2. `create_part_file` 的なヘルパを追加し、`OpenOptions` の `create_new(true)` と衝突リトライを実装する。成功したハンドルとパスだけを `TempFileGuard` に渡す。
3. `#[cfg(unix)]` で `DirBuilderExt::mode(0o700)` による新規ディレクトリ作成と、`OpenOptionsExt::mode(0o600)` による一時ファイル作成を実装する。既存ディレクトリは触らない。
4. `resolve_cache_dir` / `resolve_cache_dir_with` を `Result<PathBuf, OronoError>` に変更し、`from_pretrained` / `ensure_official_models` の呼び出しを `?` 伝播にする。
5. `fetch_following_redirects` で `Location` 長上限を検査し、テストを追加する。
6. `download_flow` 統合テストと `--features download` の全チェックを実行する。

### 落とし穴
- 衝突リトライは理論上無限になり得るため、回数上限（例: 16 回）を設けて失敗時は Download エラーにする。名前生成のカウンタ・pid・nanos は既存方式を活かす。
- `fs::create_dir_all` は既存ディレクトリのパーミッションを変更しない。0777 で先に作られた攻撃者所有ディレクトリを検出するには、`metadata` の所有者確認や symlink チェックが必要になるが、std だけでは uid 取得が難しい。少なくとも「新規作成時 0700」と「信頼できない共有 temp へ行かない」を満たし、限界をコメントに明記する。
- `ORONO_CACHE_DIR` が空白のみの場合は従来どおりプラットフォーム標準へフォールバックする。空でなければ明示パスとして使う。
- macOS の `env::temp_dir()` は通常 per-user だが、Linux では共有 `/tmp`。プラットフォーム分岐で妥協せず、フォールバック自体をやめる。
- 既存のテスト `temp_part_path_stays_in_same_cache_dir_and_is_unique` は戻り値型・リトライに合わせて更新する。
- `install_part` の Windows 向け削除→rename 分岐は変えない。

## Definition of Done
- [ ] 全 BDD シナリオが自動テストとして実装されパスする
- [ ] `download` feature の既存テスト・clippy・doc が通る
- [ ] 安全でない共有 temp フォールバックが消えている
- [ ] `from_pretrained` の rustdoc にキャッシュ先未決定時のエラーが記載されている
- [ ] コードレビュー完了
- [ ] ドキュメント（CHANGELOG 必要時）更新済み
