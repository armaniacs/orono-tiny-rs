# PBI: download `.part` 一時ファイル名の衝突耐性を向上

## ユーザーストーリー

システム管理者として、複数プロセスが同じキャッシュディレクトリを共有する場合に `.part` 一時ファイル名が衝突しないようにしたい。なぜなら、現在の `PART_COUNTER`（プロセス単位の連番）だけでは、プロセス再起動後に同じシーケンスが生成され、同一ディレクトリ内で一時ファイル名が衝突する可能性があるから。

## ビジネス価値

- マルチプロセス環境でのモデルダウンロードの信頼性が向上する
- 一時ファイル名の予測可能性が下がり、一時ファイル関連の小さな攻撃面が減少する

## BDD 受け入れシナリオ

```gherkin
Scenario: `.part` ファイル名にプロセス ID とシーケンスに加え、時間要素が含まれる
  Given `src/download.rs` の `temp_part_path` 関数
  When 同じキャッシュディレクトリで複数回 `temp_part_path` を呼び出す
  Then 生成されるファイル名が互いに異なり、プロセス再起動後も連番がリセットされずに衝突しにくい
```

```gherkin
Scenario: 一時ファイル名は常に同じキャッシュディレクトリ内に生成される
  Given キャッシュディレクトリとファイル名
  When `temp_part_path` を呼び出す
  Then 戻り値の `parent()` がキャッシュディレクトリであり、拡張子が `.part` である
```

## 受け入れ基準

- [x] `src/download.rs` の `temp_part_path` が、プロセス ID と `AtomicU64` 連番に加え、ナノ秒タイムスタンプまたは乱数を含むファイル名を生成するように変更されている
- [x] 既存テスト `temp_part_path_stays_in_same_cache_dir_and_is_unique` がパスする（ファイル名形式が変更されても親ディレクトリと `.part` 拡張子は維持）
- [x] `cargo clippy --all-targets --features download -- -D warnings` がクリーン

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- なし

### 統合テスト
- `tests/download_flow.rs` の全テストがパスすること（ダウンロードフローに影響しない）

### 単体テスト
- `src/download.rs` 内の `temp_part_path_stays_in_same_cache_dir_and_is_unique` がパスすること
- 新規: 同一ディレクトリで複数回呼び出し時にファイル名が重複しないことを確認するテスト

## 実装アプローチ

- **Outside-In**: `temp_part_path` の仕様（同じディレクトリ内、一意、`.part` 拡張子）をテストで定義し、実装を変更。
- **Red-Green-Refactor**: 既存テストを維持しつつ、衝突耐性を高める。

## 見積もり

2 ストーリーポイント（小規模実装 + テスト追加）

## 技術的考慮事項

- 依存関係: なし（`std::time::SystemTime` または `std::sync::atomic` のみ）
- テスタビリティ: `temp_part_path` は `pub(crate)` なので同クレート内でテスト可能
- 非機能要件: セキュリティ（ファイル名衝突耐性）、信頼性（マルチプロセス）

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "PART_COUNTER" src/download.rs
grep -n "temp_part_path" src/download.rs
```

### 実装手順
1. `src/download.rs` の 28 行目付近、`PART_COUNTER` の定義を確認
2. `temp_part_path` 関数（122-126 行目）を変更し、ファイル名に `SystemTime::now().duration_since(UNIX_EPOCH)` のナノ秒部分または乱数を追加
3. 例:
   ```rust
   fn temp_part_path(cache_dir: &Path, filename: &str) -> PathBuf {
       let seq = PART_COUNTER.fetch_add(1, Ordering::Relaxed);
       let pid = std::process::id();
       let nanos = std::time::SystemTime::now()
           .duration_since(std::time::UNIX_EPOCH)
           .map(|d| d.subsec_nanos())
           .unwrap_or(0);
       cache_dir.join(format!(".{filename}.{pid}.{seq}.{nanos}.part"))
   }
   ```
4. 既存テスト `temp_part_path_stays_in_same_cache_dir_and_is_unique` がパスすることを確認（ファイル名のフォーマットが変わるため、テストのアサーションを調整する必要がある場合がある）
5. `cargo clippy --all-targets --features download -- -D warnings` で確認

### 落とし穴
- `SystemTime::now()` がエラーを返す可能性（時計が戻るなど）を `unwrap_or(0)` で処理する
- ファイル名形式を変更すると、既存テストの文字列マッチングアサーションが失敗する可能性がある

## Definition of Done

- [x] `.part` ファイル名にナノ秒タイムスタンプまたは乱数が追加されている
- [x] `temp_part_path_stays_in_same_cache_dir_and_is_unique` がパスする
- [x] `cargo clippy --all-targets --features download -- -D warnings` がクリーン
- [x] `cargo test --features download` がクリーン
- [x] コードレビュー完了（GitHub PR で approve）
