# PBI: recognize_detected の rustdoc のエラー優先順位を実装と一致させる

## ユーザーストーリー
ライブラリ利用者として、`recognize_detected` が返すエラーの優先順位を rustdoc から正しく知りたい、なぜなら現在は「BudgetExceeded の後に Inference（退化 quad）」と書かれているが実装は逆で、エラーハンドリングを誤るから。

## ビジネス価値
- 呼び出し側が `InputTooLarge` / `Inference` / `BudgetExceeded` のどれを先に受けるか正しく判断できる。
- 順序をテストで固定し、今後の並べ替えで doc と実装が乖離しない。

## BDD受け入れシナリオ

```gherkin
Scenario: rustdoc の順序が実装と一致する
  Given src/lib.rs の recognize_detected の rustdoc
  When 記述順を読む
  Then InputTooLarge → Inference（退化 quad）→ BudgetExceeded の順になっている

Scenario: 退化 quad と過大な行リストが同時にある
  Given 退化 quad を1行含む 50,000 行
  When recognize_detected を呼ぶ
  Then OronoError::Inference が返る（BudgetExceeded ではない）
```

## 受け入れ基準
- [x] rustdoc の順序が実装と一致している
- [x] 退化 quad + 過大行リストで `Inference` が返ることをテストで固定
- [x] 既存の `too_many_lines_are_rejected_before_any_crop_or_backend_call` と `degenerate_and_nan_quads_are_rejected_with_their_line_index` が通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 該当なし（fake backend で完結）。

### 統合テスト
- `recognize_detected` に退化 quad と過大行数を同時に与え、`Inference` が優先されることを確認。

### 単体テスト
- rustdoc の文言は直接テストできないため、順序の根拠をコードコメントにも残す。

## 実装アプローチ
- **Red**: 退化 quad + 過大行リストのテストを追加（現状でも通る特性テスト）。
- **Green**: rustdoc の順序を修正。
- **Refactor**: 順序の意図をコメント化。

## 見積もり
1 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-33（行・crop 予算）、PBI-37（退化 quad）
- テスタビリティ: `engine(RecordingBackend { fail: true }, 32)` で画像変換後の分岐に入る。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '317,335p' src/lib.rs
```

確認済み（2026-12-14）: `src/lib.rs:325` は `InputTooLarge` → `BudgetExceeded` → `Inference` の順に書かれているが、`src/recognize/mod.rs` は `check_input_size` → 退化 quad ループ → `check_crops_budget` の順。

### 実装手順
1. 退化 quad 1 行 + 過大行リストのテストを追加。
2. rustdoc の 2 行を入れ替える。

### 落とし穴
- 0x0 画像では退化チェックと予算チェックがスキップされる（既存挙動）。テストは `page()`（300x300）を使う。
- 行リストは 50,000 件で crop 予算超過を作る（`horizontal(10.0)` で 1 行 8 frames）。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [ ] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
