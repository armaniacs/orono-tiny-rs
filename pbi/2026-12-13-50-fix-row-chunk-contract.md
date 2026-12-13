# PBI: for_each_row_chunk_mut の半端行の契約を明示する

## ユーザーストーリー
メンテナとして、`for_each_row_chunk_mut` が行境界を前提にしていることをコードとテストで明示してほしい、なぜなら現在は `items.len() % row_len != 0` でも末尾の半端行を 1 行として callback に渡し、callback 側が範囲外アクセスを起こし得るから。

## ビジネス価値
- 将来の呼び出し元が誤った長さを渡したとき、範囲外アクセスではなく契約違反として早期に検出できる。
- 既存の 4 呼び出し（letterbox）がすべて倍数であることがテストで固定される。

## BDD受け入れシナリオ

```gherkin
Scenario: 行数が割り切れない長さは debug で契約違反として検出
  Given 10 要素の items と row_len=3
  When for_each_row_chunk_mut を debug ビルドで呼ぶ
  Then debug_assert により契約違反が報告される

Scenario: 正しい長さは従来どおり処理される
  Given 9 要素と row_len=3、workers=4
  Then callback は first_row=0,1,2 に対して1回ずつ呼ばれる
```

## 受け入れ基準
- [x] rustdoc に「`items.len()` は `row_len` の倍数でなければならない」と明記
- [x] 倍数でない場合は `OronoError::Inference` を返す（`debug_assert` ではなく明示 Err）
- [x] 半端行の Err テストと 0 行の Ok テスト（debug/release 共通）
- [x] letterbox の全呼び出しが倍数であることをテストで確認（既存の worker 数テストが間接的に担保）

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 該当なし。

### 統合テスト
- 既存の `output_is_identical_for_every_worker_count` が全呼び出しの倍数前提を間接的に通す。

### 単体テスト
- 半端長の `#[should_panic]`（debug のみ）、正しい長さの first_row 連番。

## 実装アプローチ
- **Red**: 半端長の `#[should_panic]` テスト（debug）。
- **Green**: `debug_assert` を追加。
- **Refactor**: 必要なら `row_len` と `items.len()` の関係を doc に追記。

## 見積もり
1 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-41（letterbox スレッド数・valid 矩形）
- release でも安全にしたい場合は明示 Err を返す選択肢がある（戻り値は既に `Result` なので `OronoError::Inference` を返せる）。その場合は BDD の Then を「エラーが返る」に変更する。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "items.len() / row_len" src/parallel.rs
```

確認済み（2026-12-13）: `src/parallel.rs:130` は `items.len() / row_len` で整数除算し、端数を捨てる。呼び出し元は letterbox の 4 箇所で、いずれも `stride` の倍数。

### 実装手順
1. 半端長のテストを追加（`#[cfg(debug_assertions)]` + `#[should_panic]`）。
2. `let row_len = row_len.max(1);` の直後に `debug_assert_eq!(items.len() % row_len, 0, ...);` を追加。
3. doc コメントに前提を書く。

### 落とし穴
- `#[should_panic]` テストは `cfg(debug_assertions)` を付けないと `cargo test --release` で落ちる。
- `row_len == 0` は `max(1)` で 1 になる既存挙動を変えない。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [ ] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
