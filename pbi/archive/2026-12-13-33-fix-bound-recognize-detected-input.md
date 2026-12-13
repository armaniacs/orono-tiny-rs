# PBI: recognize_detected の入力行数・crop メモリ上限化

## ユーザーストーリー
ライブラリ利用者として、公開 `recognize_detected` に大量の行を渡しても巨大メモリを確保せず Err が返ってほしい、なぜなら呼び出し側が検出結果を検証せずに渡す構成でも安全であってほしいから

## ビジネス価値
50k 行で crops 約 191GiB を保持する経路を塞ぐ。現状の 256MiB 予算は crops 生成後・単一リクエスト分割前にしか効かない。測定: 50k 行入力でピーク RSS が予算内、または Err。

## BDD受け入れシナリオ

```gherkin
Scenario: 通常の頁（数十〜数百行）は従来どおり認識される
  Given 127 行の DetectedLine
  When  recognize_detected を呼ぶ
  Then  従来と同一の認識結果が返る

Scenario: 行数が上限を超えると crop 生成前に拒否される
  Given 50000 行の DetectedLine
  When  recognize_detected を呼ぶ
  Then  crop を確保する前に OronoError が返る

Scenario: 単一行で logits が予算を超える場合も拒否される
  Given 1 行で frames=1024 かつ batch 構成が予算超過となる設定
  When  recognize_detected を呼ぶ
  Then  logits 確保前に OronoError が返る
```

## 受け入れ基準
- [x] crop 生成前に「行数 × 最大 crop バイト」で予算検査する
- [x] 単一リクエストの logits（`to_vec` コピー含む）も予算に算入する
- [x] 予算超過は panic/abort でなく `OronoError`
- [x] rustdoc の「256MiB」記述と実挙動が一致する

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 行数過多入力で `recognize_detected` が Err（fake backend）

### 統合テスト
- 予算内の多行入力で分割実行され、結果が従来と一致

### 単体テスト
- 予算計算関数の境界値、`usize` オーバーフロー
- 1 行で予算超過のケース

## 実装アプローチ
- Outside-In。Red → Green → Refactor

## 見積もり
5 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-22（既存の予算機構）。PBI-32 とは独立
- テスタビリティ: 予算計算を純関数化し、確保を伴わずに検証
- 非機能要件: 検査コストは O(行数)

## 実装者向け注記

### 現状コードの確認
```bash
grep -rn "budget\|BUDGET\|crops" src/recognize/
```
フェーズ0確認済み: crop 生成前の予算検査は未実装。

### 実装手順
1. 行数過多の Err 期待テスト（Red）
2. `src/recognize/rectify.rs` の crop 最大サイズ定数から事前見積もり関数を追加
3. `src/recognize/mod.rs` の分割ロジックに logits 見積もりを統合

### 落とし穴
- 正当な大頁を拒否しないよう、上限は PBI-21 の実測式に基づく
- 既存 PBI-22 の分割結果の不変性（PBI-26）を壊さない

## DoD 確認メモ（2026-12-14）

- リファクタリング: 予算計算を `crop_bytes` / `request_retained_bytes` / `check_crops_budget` / `max_items_within_budget` に分離し、定数に根拠コメントを付けた（`src/recognize/mod.rs`）。

## Definition of Done
- [x] 全BDDシナリオが自動テストとしてパスする
- [x] E2E/統合/単体のテストが揃っている
- [x] コードレビュー完了
- [x] リファクタリング完了
- [x] rustdoc / 設計書更新済み
