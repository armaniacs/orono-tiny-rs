# PBI: letterbox のスレッド数・valid 矩形・丸め規約の整合

## ユーザーストーリー
ライブラリ保守者として、letterbox が設定した worker 数どおりに動き、valid/content 矩形と丸め規約がテストで裏付けられていてほしい、なぜなら現状は MAX_WORKERS の意味とずれ、期待値が tautology のテストで守られているから

## ビジネス価値
スレッド数の過剰生成（workers=4 で 12、workers=1 でも 3）と、上流互換の丸め差が golden hash でしか固定されない状態を解消する。

## BDD受け入れシナリオ

```gherkin
Scenario: workers=1 では追加スレッドを生成しない
  Given workers=1
  When  letterbox を実行する
  Then  生成スレッド数は 0（呼び出しスレッドのみ）

Scenario: workers=4 では最大 4 スレッド
  Given workers=4
  When  letterbox を実行する
  Then  同時スレッド数は 4 以下

Scenario: 1x1 を 1024 に拡大したときの valid 矩形
  Given 1x1 の画像
  When  1024 へ letterbox する
  Then  content 矩形と valid 矩形の関係が仕様として定義され、独立に計算した期待値と一致する

Scenario: 2x2 fast path と一般経路の丸めが一致する、または差が仕様化されている
  Given 同一の 2x2 縮小入力
  When  fast path と一般経路で処理する
  Then  結果が一致する、または差が文書化され専用テストで固定される
```

## 受け入れ基準
- [x] `rows_per_chunk` を plane 数込みで計算し、総スレッド数が workers を超えない
- [x] chunk idiom 5 箇所を共通ヘルパーに集約（PBI-30 との整合）
- [x] valid/content 矩形の定義を統一し、死コードの `.min(size)` と逆の「oversize」コメントを修正
- [x] 期待値を valid 自身から作らない独立テスト
- [x] plane 跨ぎテストが workers=3 以外でも成立
- [x] 既存 golden hash は変えない（変える場合は上流との差を実測で説明）

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 全体 letterbox の golden hash（既存）

### 統合テスト
- workers=1,2,3,4,8 で出力同一

### 単体テスト
- valid 矩形の独立計算、2x2 丸め境界（.5 の half-up と half-even の差が出る値）

## 実装アプローチ
- Outside-In。先に出力不変テストで保護してから Refactor

## 見積もり
5 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-40（長さ検証）と同ファイル
- 非機能要件: 数値出力不変

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "rows_per_chunk\|div_ceil\|MAX_WORKERS" src/detect/letterbox.rs src/parallel.rs
```
フェーズ0確認済み: 未対処。

### 実装手順
1. スレッド数計測テスト（Red）→ ヘルパー集約 → valid 矩形

### 落とし穴
- 丸め差は OpenCV 4.11 規約の移植に由来する（NOTICE 帰属を維持）。変更前に上流挙動を一次情報で確認する

## DoD 確認メモ（2026-12-14）

- ドキュメント: valid 矩形が content 矩形の部分集合であることを `src/detect/letterbox.rs` のコメントに記述し、CHANGELOG に追記した。

## Definition of Done
- [x] 全BDDシナリオが自動テストとしてパスする
- [x] E2E/統合/単体のテストが揃っている
- [x] コードレビュー完了
- [x] リファクタリング完了
- [x] ドキュメント更新済み
