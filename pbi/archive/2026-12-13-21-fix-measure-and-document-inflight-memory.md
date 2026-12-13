# PBI: 認識器ピークメモリの実測と推定式の文書化（コード変更なし）

## レビュー指摘

- `R-02`（code review 2026-12-13 / Critical #2）のうち**測定・文書化**部分: 並列化により、同時に保持する logits が `workers × max_batch_size` 分で乗算されるが、計測は行数の少ない合成頁の RSS（-5 MB）のみで、この乗算は未測定。
- 既定値（workers=4、`max_batch_size`=32、バケット 32 フレーム、`VOCAB_SIZE`=8708）では logits 1 件が約 34 MiB、同時に約 136 MiB になる計算。この事実がコード・設定・評価レポートのどこにも書かれていない。

## ユーザーストーリー

ライブラリメンテナとして、認識器のピークメモリが何で決まるのかを式と実測で把握したい、なぜなら利用者が頁サイズと設定からメモリを見積もれず、`max_batch_size` を上げたときの影響も説明できないから

## ビジネス価値

- ピークメモリの推定式 `workers × batch × steps × VOCAB_SIZE × 4 バイト` を一次資料に置き、設定変更時の判断材料にする
- 後続 PBI-22（inflight 上限実装）が「どの予算で上限を決めるか」の根拠を得る
- 測定方法: 32 行級の長行頁を複数回処理し、`/usr/bin/time -l` のピーク RSS と logits 常駐の推定値を突き合わせる

## BDD受け入れシナリオ

```gherkin
Scenario: 推定式と実測が同じ桁で一致する
  Given バケット 32 フレームに揃う長行 32 行の合成頁がある
  When  実モデルで 10 頁連続処理し、ピーク RSS を計測する
  Then  推定式から求めた logits 常駐量が実測の増分に包含され、式と実測値が docs に記録されている

Scenario: 並列度によるメモリ差が測れる
  Given 同じ頁と実モデルがある
  When  並列度 1 と 4 で処理する
  Then  ピーク RSS の差が logits 常駐 3 件分程度であることが記録されている

Scenario: 利用者が設定からメモリを見積もれる
  Given OronoConfig::max_batch_size の rustdoc を読む
  When  ピークメモリの決まり方を確認する
  Then  同時実行数との乗算であることと推定式への参照が書かれている
```

## 受け入れ基準

- [x] `docs/eval/2026-12-12-ppocrv6-comparison.md` に節を追加し、推定式・測定条件（頁、行数、バケット幅、並列度、`--release`）・実測ピーク RSS・logits 常駐の推定値を記録する（§10）
- [x] `src/config.rs` の `max_batch_size` rustdoc に「同時に保持する logits は並列度との積になり得る」旨を追記する
- [x] CHANGELOG の該当項目に、メモリ特性が並列度依存であることを追記する
- [x] **コード（`src/` のロジック）を変更しない**。測定用の一時スクリプトをコミットする場合は `examples/` 配下に限定し、既定ビルドに影響させない（`examples/eval_bench/generate_long_lines.py` のみ追加）
- [x] モデルバイナリ・実スキャン画像をコミットしない（`AGENTS.md` の絶対制約）
- [x] `cargo doc --no-deps` が警告なく通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 32 行級の長行頁を実モデルで処理し、交互 A/B（並列度 1 / 4）でピーク RSS を比較（`/usr/bin/time -l`、各 3 回の中央値）

### 統合テスト

- なし（挙動を変えないため）

### 単体テスト

- なし。ただし推定式を rustdoc に書く際、`VOCAB_SIZE`・`KIBINAGO_FRAME_WIDTH` の値をコードから再確認する

## 実装アプローチ

- **Outside-In**: まず「頁の行長がバケット 32 に揃う」fixture を作り、現状の並列度でメモリを実測する
- **Red-Green-Refactor**: 該当なし（ドキュメント＋測定）
- **リファクタリング**: 該当なし

## 見積もり

1 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし（後続の PBI-22 が本 PBI の測定結果を入力にする）
- テスタビリティ: 測定は手動。再現コマンドを docs に残す
- 非機能要件: 測定は負荷変動の影響を受けるため、単発値ではなく交互実行と中央値で記録し「参考値」と明記する（PBI-18 と同じ手法）
- 注意: logits 以外（tract の中間活性・packed 入力）も含めた総量はモデル依存のため、式は「下限の見積もり」であると明記する

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# 同時保持している範囲（requests 一括構築 → outputs 保持）
sed -n '123,151p' src/recognize/mod.rs
# 並列度の決定（tract は最大 4）
sed -n '8,13p' src/parallel.rs
grep -n "fn recognizer_parallelism" -A 3 src/backend/tract.rs
# 語彙次元とバケット幅
grep -n "VOCAB_SIZE\|KIBINAGO_FRAME_WIDTH" src/backend/mod.rs
# max_batch_size の既定と検証
sed -n '9,18p' src/config.rs
```

確認済み（2026-12-13）: `chunks(parallelism)` で `requests` を一括構築し、`outputs` を全件受けてから復号する。`default_worker_count()` の上限は 4。`VOCAB_SIZE = 8708`、バケット幅は 8 フレーム。

### 実装手順

1. 長行 32 行が同一バケットに揃う fixture を用意する（`scripts/generate_synthetic_eval.py` を利用するか、評価用に手元生成）。
2. 並列度 1 と 4 で 10 頁連続処理し、`/usr/bin/time -l` のピーク RSS を各 3 回記録する。
3. 推定式と実測を eval レポートの新節へ記入し、条件と「参考値」の注記を添える。
4. `config.rs` の rustdoc と CHANGELOG に乗算特性を追記する。

### 落とし穴

- 「バケット 32 フレーム」は `FRAME_BUCKET_SIZE = 8` と行長から自動で決まる。意図的に揃えるには行長（画素）を調整する必要がある。
- macOS の `maximum resident set size` は解放済みメモリを含まないため、logits 常駐の差がそのまま出ないことがある。差が出ない場合は「下限の見積もり」として記録し、無理に一致させない（AGENTS.md の「事実と推測を混ぜない」）。
- 同日に他 PBI の計測を行うと負荷が混ざる。PBI-18 と同様に他プロセスを止めて実施する。
- この PBI では上限を実装しない。「無制限である事実」を記録するだけで、修正は PBI-22。

## Definition of Done

- [x] 全BDDシナリオがドキュメント上で満たされている（測定条件・値・再現コマンドを記載）
- [x] 推定式が eval レポート・`config.rs` rustdoc・CHANGELOG の 3 箇所から参照できる
- [x] `cargo doc --no-deps` が警告なく通る
- [x] コードレビュー完了
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）

## 実装メモ（2026-12-13）

- 測定: Apple M1、`--release`、`tract`、`max_batch_size=32`、`--warmup 1 --runs 3`、10 頁。全行がバケット 32 フレーム（`steps=32`）に揃うことは一時計測（未コミット）で確認した。
- ピーク RSS の中央値: 1 行頁 309,444,608 B（並列度 4）/ 309,133,312 B（並列度 1）、32 行頁 451,149,824 B / 536,428,544 B、127 行頁 1,180,368,896 B / 595,673,088 B。
- BDD シナリオ 2 の「並列度の差が logits 常駐 3 件分程度」という仮定は確認できなかった。差は頁の行数とバッチ形状に依存し、32 行頁では並列度 4 の方が小さく、127 行頁では約 2 倍になった。理由は `docs/eval/2026-12-12-ppocrv6-comparison.md` §10.4 に記録した。
- `src/` のロジック変更はない。並列度 1 の比較は測定専用ビルド（`recognizer_parallelism()` を一時的に 1 へ変更）で行い、コミットしていない。
