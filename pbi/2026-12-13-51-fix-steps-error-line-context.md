# PBI: recognizer 出力契約エラーに行の文脈を付与する

## ユーザーストーリー
利用者として、`steps` が行のフレーム数より小さいときに、どの行で起きたかをエラーメッセージから知りたい、なぜなら他のデコードエラーには行番号・向き・quad が付くのに、この分岐だけ文脈がないから。

## ビジネス価値
- バグ報告時に「どの行の quad が原因か」がすぐ分かる。
- エラー生成を共通ヘルパに寄せることで、今後の分岐追加でも文脈の付け忘れが起きない。

## BDD受け入れシナリオ

```gherkin
Scenario: steps 不足のエラーに行番号が含まれる
  Given 3行目が長く steps=1 を返す fake backend
  When recognize_detected を呼ぶ
  Then メッセージに "line 2" と向きと quad が含まれる

Scenario: steps=0 はリクエスト全体の異常として報告される
  Given steps=0 を返す backend
  Then UnexpectedOutputShape が返り、行番号は含まれない（特定できないため）
```

## 受け入れ基準
- [x] `steps < original_frames` のエラーに line index / orientation / quad が含まれる
- [x] steps==0 の扱い（行特定不能）がコメントで説明されている
- [x] 既存テスト `steps_shorter_than_original_frames_is_an_unexpected_output_shape` を文脈確認まで拡張（後続 slot の行番号テストも追加）

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 該当なし（fake backend の単体で完結）。

### 統合テスト
- `recognize_detected` で複数行・複数グループを跨いだとき、`index` が元の `lines` の添字であることを確認（既存の nonfinite テストと同型）。

### 単体テスト
- エラー文字列に line index / orientation / quad が含まれること。
- steps=0 のメッセージに行番号が含まれないこと。

## 実装アプローチ
- **Red**: メッセージ内容を assert するテストに変更。
- **Green**: 文脈付与ヘルパを導入して両分岐で使う。
- **Refactor**: 既存の greedy_decode の map_err と重複を統合。

## 見積もり
1 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-37（行文脈付きエラー）
- テスタビリティ: `RecordingBackend` の `steps_override` で再現できる。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '390,440p' src/recognize/mod.rs
```

確認済み（2026-12-13）: `src/recognize/mod.rs:421` の `if steps < original_frames` は `UnexpectedOutputShape` を返すだけで行情報を含まない。一方 `greedy_decode` のエラーは line index を付ける。

### 実装手順
1. `fn with_line_context(index: usize, lines: &[DetectedLine], err: OronoError) -> OronoError` を追加。
2. 両方の分岐で使う。
3. テストを `msg.contains("line 2")` まで強める。

### 落とし穴
- `index` は呼び出し元 `lines` の添字（バッチ内 slot ではない）。
- steps==0 は行を特定できないので、無理に行番号を付けない。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [ ] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
