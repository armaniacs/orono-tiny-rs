# PBI: 認識器フレームバケット統合（推論呼び出し削減、公開API不変）

## ユーザーストーリー

`pdfukei` メンテナとして、行長がばらつく頁でも認識器の推論呼び出し回数を減らしたい、なぜなら呼び出し毎の固定オーバーヘッドを削減しつつ認識結果を変えずに高速化したいから

## ビジネス価値

- 現状は `(orientation, frames)` 完全一致でのみバッチ化されるため、行長がばらつくと推論呼び出しが分裂する（例: 合成 `mixed` 頁）。frames をバケットへ寄せて統合し、呼び出し回数を削減する
- 公開API・`OronoConfig` 項目の変更なし（バケット幅は内部定数または既存 `max_batch_size` との相互作用のみ）
- 測定方法: `RecordingBackend` 互換の呼び出し回数計測＋合成10頁のCER差分 `0.00pt`

## BDD受け入れシナリオ

```gherkin
Scenario: 行長がばらつく頁で推論呼び出しが減り結果が同一になる
  Given frames が 3 種類に散らばる 10 行の頁がある
  When バケット統合ありで認識する
  Then run_recognizer 呼び出し回数が散らばり数より少なく、全行テキストが統合前と同一である

Scenario: max_batch_size=1 や単一 bucket でも正しく動作する
  Given max_batch_size=1 の設定と全行同 frames の頁がある
  When 認識する
  Then 呼び出し回数・結果ともに統合前と同一である

Scenario: 極端な長短行が混在しても精度が変わらない
  Given 最短と最長で frames が大きく異なる行を含む頁がある
  When 認識する
  Then 各行テキストが統合前と同一であり、パディング由来のゴミ文字が出ない
```

## 受け入れ基準

- [x] 合成 `mixed` 2頁の `run_recognizer` 呼び出し回数が現行以下（テストで計数）
- [x] 合成10頁の頁別CERが現行と **0.00pt差分**
- [x] 認識中央値が回帰しない（`eval_bench` 着手前後比較、悪化なし）
- [x] 公開API・`OronoConfig` の変更なし

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- `eval_bench` 着手前後の中央値・CER差分レポート（速度は参考値、CER同一が必須）

### 統合テスト

- `RecordingBackend` での呼び出し回数テスト（散らばり fixture で統合前より減少）
- バケット境界値テスト（境界ちょうどの frames が正しいバケットに入る）
- `max_batch_size` との相互作用テスト（チャンク分割が壊れない）

### 単体テスト

- frames→bucket マッピング関数のテスト（単調性・境界値・異常値 0 の扱い）
- パディング内容のテスト（パディング領域が認識に影響しない）

## 実装アプローチ

- **Outside-In**: 呼び出し回数の統合テストを Red で書き、現行実装で失敗を確認してから実装
- **Red-Green-Refactor**: マッピング関数→グループ化→呼び出しの順に実装
- **リファクタリング**: バケット幅定数の命名と配置を見直す

## 見積もり

3 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし（PBI-16 と独立。併用時は相乗効果が期待できる）
- テスタビリティ: `RecordingBackend` が呼び出し `(orientation, batch, frames, x.len())` を記録済みでそのまま使える
- 非機能要件: バケットへの切り上げは入力テンソルを大きくするため、削減効果とトレードオフを `eval_bench` で確認すること

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# 完全一致でのみグループ化されていることを確認
grep -n "groups.iter_mut().find" src/recognize/mod.rs
# frames の算出箇所を確認
grep -rn "frames" src/recognize/rectify.rs | head -10
# max_batch_size の既定値（32）と検証を確認
grep -n "max_batch_size" src/config.rs
```

確認済み（2026-12-13）: グループ化は `(orientation, frames)` 完全一致（`src/recognize/mod.rs`）。`max_batch_size` 既定 32。バケット統合は未実装。

### 実装結果（2026-12-13）

- 内部定数 `FRAME_BUCKET_SIZE = 8` でフレーム数を切り上げ、近い行長を同じ `(orientation, bucket)` グループにまとめた。
- Crop の長軸末尾に白（`0.0`）を padding して詰める。CTC デコードは `crops[index].frames` までに制限し、padding 由来の文字を防ぐ。
- 同じ元フレーム長だけのグループは PBI-16 の並列分割を維持し、複数の元フレーム長を含む小グループは 1 バッチにまとめる。
- 合成 10 頁の頁別 CER は変更前と全頁で一致（0.00pt）。最終計測の認識中央値は 113.4 ms → 79.2 ms、合計中央値は 1883.2 ms → 1374.6 ms（速度は負荷変動を含む参考値）。詳細は評価レポート §7。

### 実装手順

1. 散らばり fixture での呼び出し回数テストを Red で書く。
2. frames→bucket マッピング（例: 切り上げ量子化）の単体テスト＋実装。
3. グループ化キーを `(orientation, bucket)` に変更し、パディングして詰める。
4. 合成10頁でCER差分 0.00pt と呼び出し回数削減を確認する。

### 落とし穴

- パディングが CTC デコードに影響しないこと（`steps.min(*frames)` との相互作用に注意。関連: PBI-13 の `steps.min(frames)` 意図コメント）。
- バケット幅を大きくしすぎると逆に遅くなる（テンソル肥大）。`eval_bench` で効果を確認してから幅を決める。

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
