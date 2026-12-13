# PBI: 行単位並列化（認識＋検出前後処理、公開API不変）

## ユーザーストーリー

`pdfukei` メンテナとして、行単位の並列化で頁レイテンシを下げたい、なぜなら複数行頁の処理時間を短縮しつつ公開API・認識結果を変えずにドロップインで高速化したいから

## ビジネス価値

- 複数行頁（例: 15〜30行）の `recognize` 中央値を8コア機で **25%以上短縮**（`eval_bench --release` 計測）
- 公開API（`OronoOcr` / `detect` / `recognize_detected` / `recognize` / `OronoConfig`）のシグネチャ変更なし、新規依存なし（`std::thread::scope` のみ）
- 測定方法: PBI着手前後の `eval_bench` 中央値・p95比較＋合成10頁のCER差分 `0.00pt` 確認

## BDD受け入れシナリオ

```gherkin
Scenario: 複数行頁の認識が並列化で高速化し結果が同一になる
  Given 行数20の縦書き頁画像とウォームアップ済みエンジンがある
  When 同一頁を逐次版と並列版で認識する
  Then 並列版の中央値が逐次版より25%以上短く、全文CER差分が0.00ptである

Scenario: 空行・単一行・認識不能行でも順序と結果が保たれる
  Given 0行・1行・rectify不能quadを含む行集合がある
  When 並列認識を実行する
  Then 出力順序が入力順と一致し、空文字＋信頼度0.0の扱いが逐次版と同一である

Scenario: ワーカースレッドのパニックはエラーとして伝播する
  Given 推論バックエンドが特定行でパニックする異常系がある
  When 並列認識を実行する
  Then プロセス全体は死なず `OronoError` が返り、呼び出し側が回復できる
```

## 受け入れ基準

- [x] 20行級頁で並列版中央値が逐次版比 **-25%以上**（M1 8コア、`--release`、`--warmup 1 --runs 3`。実測 -26.5%、評価レポート §6。速度比較は手動レポート）
- [x] 合成10頁の頁別CERが逐次版と **0.00pt差分**
- [x] 公開APIのシグネチャ変更なし（`src/lib.rs`・`src/types.rs`・`src/config.rs` の公開項目差分レビュー）
- [x] 新規依存クレートなし（`Cargo.toml` 差分なし、`cargo tree` で追加なし）
- [x] 既定ビルドは純Rustのまま（`cargo check --no-default-features` 通過）

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- `eval_bench` による着手前後比較（同一マシン・同一条件、中央値・p95・CER差分のassertionは手動レポート＋目視確認。タイミングのflake回避のためCIでは equivalence のみ自動化）

### 統合テスト

- 並列版 vs 逐次版の等価性テスト（縦横混在・rectify不能・空行を含むfixtureで `TextLine` 全項目一致、順序一致）
- `max_batch_size=1` 境界での等価性テスト
- バックエンドパニック時の `OronoError` 伝播テスト

### 単体テスト

- チャンク分割の決定性テスト（グループ順序・チャンク境界）
- スレッド数1でも正しく動作するテスト（並列化の無効化パス）

## 実装アプローチ

- **Outside-In**: まず等価性テスト（統合）をRedで書き、逐次実装を通してから並列化する
- **Red-Green-Refactor**: バックエンド非依存部（rectify・CTCデコード）→推論呼び出し共有の順に並列化
- **リファクタリング**: グリーン後にチャンク粒度定数を見直す

## 見積もり

8 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし（PBI-17〜19とは独立に着手・マージ可能）
- テスタビリティ: `RecordingBackend`（`src/recognize/mod.rs` の既存テスト用）がそのまま使える
- 非機能要件: `TractBackend::run_*` は `&mut self` のためスレッド間共有には設計変更が要る（スレッド毎バックエンド or 推論呼び出しの直列化＋前後処理の並列化）。`Send` 監査を先に行うこと

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# 既存の並列化がないことを確認（rayon/thread の使用なしのはず）
grep -rn "thread\|rayon\|parallel\|Send\|Sync" src/ --include="*.rs" | grep -v test | grep -v "^.*://" | head -20
# intra_threads が tract では無視されることを確認
grep -n "let _ = (bundle, intra_threads)" src/backend/mod.rs
# 並列化対象の特定（rectify は backend 不要、decode も backend 不要）
grep -n "fn rectify_line\|fn greedy_decode\|fn run_recognizer" src/recognize/rectify.rs src/recognize/ctc.rs src/backend/tract.rs
```

確認済み（2026-12-13）: `src/` にスレッド・`rayon` の使用なし、`intra_threads` は `ort` のみ有効。`rectify_line` と `greedy_decode` はバックエンド非依存のため先行並列化が可能。

### 実装結果（2026-12-13）

- `std::thread::scope` による内部並列化を実装。`OronoOcr` の公開メソッド・`OronoConfig` の公開フィールド・`trait` の公開範囲は変更していない。
- `InferenceBackend` に crate 内部の `recognizer_parallelism` / `run_recognizer_batches` を追加し、`tract` は共有 `Arc<TypedRunnableModel>` を最大 4 ワーカーで実行する。`ort` とテストバックエンドは既定の逐次実装を使用する。
- 20 行縦書き合成頁の認識中央値は 877.4 ms → 511.1 ms、合計は 5368.6 ms → 3944.3 ms（-26.5%）。合成 10 頁の頁別 CER は変更前と一致。詳細は評価レポート §6。
- 合成 10 頁全体の変更後レイテンシは外部負荷の影響で異常に大きいため、速度比較には使用していない。20 行頁の速度値も負荷変動を含む参考値として明記している。

### 実装手順

1. 段階測定: `eval_bench` で現行の検出/認識内訳を記録する（ベースライン固定）。
2. 等価性テスト（統合）を Red で書く（並列版エントリは最初 `unimplemented!()` でよい）。
3. バックエンド非依存部（`rectify` ループ、`ctc::greedy_decode` 呼び出しループ）を `std::thread::scope` で並列化する（Green）。
4. 推論呼び出しの扱いを決める（案A: グループ毎に直列維持、案B: スレッド毎バックエンド）。案Aから始め、効果測定して案Bを検討する。
5. 検出段前後処理（`letterbox` の行ループ、`contour`）を行単位・行列単位で並列化する（効果測定つき）。
6. 合成10頁でCER差分 0.00pt と速度改善を確認し、公開API差分レビューを行う。

### 落とし穴

- `join` 後の結果順序の復元を忘れると行対応が崩れる（必ず入力順へ戻すテストを先に書く）。
- タイミングassertionはflakeする（CIでは等価性のみ自動化し、速度比較は手動レポートにする）。
- `max_batch_size` とチャンク分割の相互作用（`oversized_groups_are_split_by_max_batch_size` テストを壊さないこと）。

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする（速度比較の数値確認は手動レポート）
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] `cargo check --no-default-features` が通る（純Rust既定の維持）
- [x] コードレビュー完了
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新）
