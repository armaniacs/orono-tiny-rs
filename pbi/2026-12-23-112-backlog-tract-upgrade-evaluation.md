# PBI: tract 0.23.12 以降へのアップグレード評価（認識速度・出力パリティ）（backlog）

## ユーザーストーリー
保守担当者として、tract-onnx を 0.23.12 以降へ上げられるかどうかを、認識速度と出力パリティの実測で判断してほしい。0.23.12 は認識が約 23% 遅くなり、drill の一部ページで出力も変わったため、0.2.7 では 0.23.11 に固定している。固定を解除できる条件を明確にしたい。

## ビジネス価値
- 上流のバグ修正・最適化を取り込めるかをデータで判断でき、固定を漫然と続けない。
- 認識速度の退行をリリース前に検出する計測手順（同一モデル・同一ページ・interleaved A/B）を再利用できる。

## 優先度
- RICEスコア: 0.30（Reach=2 / Impact=1 / Confidence=0.5 / Effort=3 SP）
- 根拠: 0.23.12 には OCR 向けの新しい書き換え（`ocr_pruned_ffn`）も入っており、将来の改善余地はある。**再開条件**: tract 0.23.13 以降のリリース、または 0.23.12 の認識速度回帰の修正が上流に入ったとき。あるいは認識速度以外の理由（セキュリティ修正等）でアップグレードが必要になったとき。

## BDD受け入れシナリオ

```gherkin
Scenario: アップグレード候補が認識速度で退行しない
  Given v0.2.7（tract 0.23.11 固定）の eval_bench と、同じソースを 0.23.12 以降でビルドした eval_bench がある
  When long_lines/set127_10 を interleaved A/B で計測する
  Then 認識中央値の差が計測ノイズ範囲（目安 ±5%）に収まる

Scenario: 出力パリティが保たれる
  Given 上記の 2 バイナリがある
  When synthetic / long_lines/set / set127_10 / drill/kokugo を実行する
  Then 全ページで出力テキストと行数が一致する（drill は正解が仮でも比較対象）

Scenario: 退行が残る場合は固定を維持する
  Given 0.23.12 以降で認識速度または出力差が再現する
  When リリース判断を行う
  Then Cargo.toml の固定を維持し、計測値と理由を docs/eval に記録する
```

## 受け入れ基準
- [ ] 候補バージョンで `cargo check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [ ] `src/backend/tract/rewrite.rs` の `EinSum` フィールド対応（旧 `q_params` / `operating_dt` と新 `quantized` / `compute_dt` / `out_dt` の意味対応）を方針付きで実装する
- [ ] v0.2.7 の固定版バイナリとの interleaved A/B を set127_10 で行い、認識中央値の差を記録する
- [ ] 4 データセットの出力パリティを確認する
- [ ] 結果を `docs/eval/` に記録し、固定解除または維持を CHANGELOG に反映する

## テスト戦略（t_wadaスタイル）

### 統合テスト
- 既存の全 feature 組み合わせ check / clippy と通常テストを候補バージョンで実行する。

### 計測
- 同一モデル・同一ページで interleaved A/B（`scripts/bench_ab.py`）。set127_10 は 3 ラウンド、出力パリティは 4 データセット。

## 実装アプローチ
- **Red**: 0.23.12 で現行の期待テストが通ることを確認する（コンパイル修正が必要なら最小限）。
- **Green**: Cargo.toml の固定を外し、ロックを更新してビルド・計測する。
- **Refactor**: 結果に応じて固定を維持または解除し、理由と数値を記録する。

## 見積もり
3 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 0.23.12 の `EinSum` は `quantized: bool` / `compute_dt: Option<DatumType>` / `out_dt: DatumType` を持つ。旧 `q_params.is_some()` は `quantized`、旧 `operating_dt` は「宣言済み compute が f32 かつ出力が f32」に対応させた。
- 0.23.12 の計測（2026-12-23）: set127_10 で認識中央値 +22.3%、4 データセットで一貫して +20〜+26%。drill は 10/16 ページのみ出力一致（CER は 5.2049 → 5.2060 でほぼ同一）。
- 上流の変更点には BF16 経路や `ocr_pruned_ffn` の追加があり、速度差の原因は未特定。必要なら上流への issue 化も行う。

## Definition of Done
- [ ] 再開条件を満たしている
- [ ] 全 BDD シナリオが計測・テストとして実施済み
- [ ] アップグレード可否の判断と根拠が `docs/eval/` に記録済み
- [ ] 固定解除時は全 feature 組み合わせ check / clippy と通常テストが通る
- [ ] コードレビュー完了
