# PBI: tract plan キャッシュの実頁カバレッジ検証と warmup 整合

## ユーザーストーリー
ライブラリ利用者として、実頁の認識で plan cache がほぼ効き、warmup が無駄にならないでほしい、なぜなら miss は 200ms〜1.7s かかり、warmup の 4 枠が実頁に一致せず死蔵されているから

## ビジネス価値
実頁（31 行で 8 キー等）での cache ヒット率を測定し、容量・warmup 設計の根拠を実測で得る。

## BDD受け入れシナリオ

```gherkin
Scenario: 実頁相当の入力で必要キー数が測定される
  Given 31 行頁相当の合成入力
  When  認識を実行する
  Then  生成された plan キー数と miss 回数が記録される

Scenario: warmup したキーが実頁で再利用される
  Given warmup 済みエンジン
  When  代表的な頁を認識する
  Then  warmup のキーのうち少なくとも設計した割合が hit する

Scenario: キー数が容量を超える場合に thrash しない
  Given キー数 > 16 となる入力
  When  同一頁を 2 回認識する
  Then  2 回目の miss 数が仕様で定めた上限以内
```

## 受け入れ基準
- [x] 実頁分布（フレーム数ヒストグラム）の実測値を記録（実スキャンはコミットしない。`eval-local/` のみ）。ADR 0002 に記録
- [x] 容量（16 FIFO）と warmup キーの設計判断を ADR 化（合成頁の実測に基づく。`docs/adr/0002-plan-cache-capacity.md`）
- [x] 並列 `run_recognizer_batches` を通る cache テスト（合成頁、`#[ignore]`・要モデル）
- [x] 判断結果に応じて warmup キー・容量を変更（容量 16 から 32。warmup キーは変更なし）

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 合成頁で hit/miss カウンタを検証

### 統合テスト
- tract の並列 run 経由の cache 挙動

### 単体テスト
- FIFO 追い出し、キー生成（8 刻み / exact-frame）

## 実装アプローチ
- 計測 → 判断 → 変更の順（Phase 0 スパイク的）。数値は実測のみ記載

## 見積もり
5 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-29 のキー設計
- テスタビリティ: 計測用カウンタは `cfg(test)` または非公開 API

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "warmup\|plan_cache\|PLAN_CACHE\|16" src/backend/mod.rs src/backend/tract.rs src/lib.rs
```
フェーズ0確認済み: 実頁キー数の測定テストは未実装だった。`real_pages_plan_key_distribution_is_recorded`（`#[ignore]`）を追加し、2026-12-14 に 28 枚で実行した。

### 実装手順
1. カウンタ追加 → 合成頁で測定 → 設計判断

### 落とし穴
- 指摘の数値（8 キー、200ms〜1.7s）は報告値であり、この PBI で再測定して置き換える

## Definition of Done
- [x] 全BDDシナリオが自動テストとしてパスする（実モデルを要するものは `#[ignore]`、`ORONO_MODELS_DIR` 指定でパス確認）
- [x] 測定結果が ADR に記録されている（合成頁と実頁 28 枚）
- [x] コードレビュー完了
- [x] リファクタリング完了
- [x] ドキュメント更新済み
