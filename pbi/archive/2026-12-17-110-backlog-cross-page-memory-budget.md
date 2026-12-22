# PBI: エンジン横断のページメモリ予算で複数ページ同時処理のピークメモリを上限化する（backlog）

## ユーザーストーリー
高解像度ページを `recognize_pages` で複数同時処理する運用者として、同時実行中のページ全体のメモリ使用量が制御された上限を超えないようにしてほしい。現在はページごとに最大約 403 MB の RGB8 バッファと検出入力・認識作業領域を持ち、ページ内予算はあってもページ間で共有されないため、concurrency 2 で単純に倍になり得るからだ。

## ビジネス価値
- 複数ページ同時処理でもプロセスのピーク RSS を予測可能な範囲に収め、OOM リスクを下げる。
- ページの推定確保バイト数に基づく予約制御で、小さなページは並列、大きなページは自然に直列化する。
- 出力・公開 API は変更せず、既存の単一ページ予算（256 MiB 系）と整合させる。

## 優先度
- 順位: 11 / 12
- RICEスコア: 0.60（Reach=3 / Impact=2 / Confidence=0.5 / Effort=5 SP）
- 根拠: 効果は大きいが、PBI-100 / 103 / 105 で 1 ページあたりの実使用量を下げた後の実測なしに既定値や方式を決められない。デッドロック・公平性・公開設定の設計判断も必要。**再開条件**: PBI-100・103・105 完了後に計測を行い、複数ページ同時処理のピークが問題になる（または予算値を決める根拠データが揃う）こと。

## BDD受け入れシナリオ

```gherkin
Scenario: 大きなページ 2 枚が同時に予算を超えない
  Given 1 枚で予算の大半を使うページ画像が 2 枚あり、ページ予算が設定されている
  When recognize_pages を concurrency 2 で実行する
  Then 2 枚目は 1 枚目のページ処理用バッファが解放されてから開始され、同時確保量は予算内に収まる

Scenario: 単一ページが総予算を超える場合は単独で実行される
  Given 1 ページの推定確保量が総予算より大きい上限内画像がある
  When recognize_pages を実行する
  Then 他のページを待たせず単独で実行を許可され、既存どおり結果を返す（デッドロックしない）

Scenario: 結果と公開 API は変わらない
  Given 複数の通常ページがある
  When 予算導入後に recognize_pages を実行する
  Then ページ順・各ページの認識結果・エラーは導入前と一致する
```

## 受け入れ基準
- [x] `OronoOcr` にエンジン共有のページメモリ予約機構（`Arc` 共有のカウンタ＋Mutex/Condvar など std のみ）を導入し、ページ処理開始前に推定バイト数を予約、RAII ガードで成功・エラー・panic の全経路で解放する
  - 実装: `src/page_budget.rs` の `PageBudget`（`Mutex<BudgetState>` + `Condvar`、std のみ）と `PageReservation`（`Drop` で解放）。`OronoOcr` が 1 つの `PageBudget` を保持し、`recognize_shared` / `detect_shared` / `recognize_detected_shared` の入口で予約する。`Arc` は不要（スコープ付きスレッドが `&self` を共有するため借用で足りる）。
- [x] 予約は `to_rgb8()` による大きな確保前に行い、最終的なページ準備（PBI-107 の単一生成関数）と整合させる
  - 実装: `reserve_page_memory` が `check_input_size` を通してから予約し、その後 `PreparedPage::from_dynamic` が同じ寸法で RGB8 を生成する。ゼロ寸法は 0 バイト予約。
- [x] 予算値の決定方法（既定値、必要なら `OronoConfig` / `PagesOptions` への非破壊追加）を計測結果に基づいて決め、ドキュメント化する
  - 実装: `OronoConfig::page_memory_budget_bytes: Option<usize>`（既定 `None`）と `with_page_memory_budget_bytes` を追加。計測は [docs/eval/2026-12-23-pbi110-page-memory-budget.md](../../docs/eval/2026-12-23-pbi110-page-memory-budget.md) に記録（4 大ページ concurrency 4: 上限なし 1059.5 MiB → 370 MiB 予算で 548.7 MiB、出力一致）。
- [x] 単一ページの推定確保量が総予算を超える場合は単独実行を許可し、既存の「単一リクエストは予算上限しない」方針と揃える
  - 実装: 超過ページは予算全体を予約し、他のページが終わるまで待って単独実行する（永久待機しない）。`oversized_pages_run_alone_under_a_small_budget` で固定。
- [x] 待機中に別ページが完了すれば起床して予約を再試行する。単純なタイムアウトや busy-loop にしない
  - 実装: 解放時の `notify_all` と `Condvar::wait` のループ再確認（偽起床対応）。`exact_fit_waits_for_release_and_wakes_up` で固定。
- [x] 既存の `PagesOptions::concurrency`、backend が並列ページ非対応時の直列化、`Break` 時の in-flight 終了契約を維持する
  - 既存テスト（`pages_are_serialized_when_backend_does_not_support_parallel_pages`、`break_stops_new_pages_and_waits_for_in_flight_ones`、`held_images_never_exceed_concurrency` 等）が通過。
- [x] 出力不変性テストと既存ページ API テストが通る
- [x] 実測データ（ページサイズ・同時実行数・ピーク RSS）を `docs/eval/` に記録する

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- モック backend + サイズの異なる複数ページで `recognize_pages` の結果順・結果内容・エラー分離が不変であることを確認する。
- 実際の大きな画像ではなく、予約機構を注入可能なテストハーネスで予算境界を再現する（数十 MB の実確保を避ける）。

### 統合テスト
- 予算を小さくしたテスト用設定で、2 ページの同時進行が予約により直列化されること、単一ページ超過時は進行できることを確認する。
- ページ認識が途中でエラー/panic しても予約が解放され、次ページが進むことを確認する。

### 単体テスト
- 予約カウンタ・Condvar 待機・RAII 解放の境界テスト（空きちょうど、不足、超過単一ページ、待機中起床）。
- 複数スレッドからの同時予約・解放でカウンタが負にならないこと、デッドロックしないことを反復テストする。

## 実装アプローチ
- **Red**: 予約機構の境界テストと、予算により同時進行が制限される MockBackend テストを先に書く。
- **Green**: `OronoOcr` に共有予算を追加し、ページ処理入口で予約ガードを取得する。
- **Refactor**: ページ準備（PBI-107）と予約位置を整理し、文書化する。

## 見積もり
5 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-100（RGB 直接 crop）、PBI-103（ロジット所有権）、PBI-105（letterbox ストリーミング）完了後に計測してから着手。PBI-107 の準備関数に依存する設計になる可能性が高い。
- 新規依存は追加せず std の `Mutex` / `Condvar` で実装する（async ランタイム非依存）。
- 既存のポイズン方針（`PoisonError::into_inner` で回復）と panic 安全な RAII 解放を守る。
- 予約を取る順序とページワーカーの permit 待ち（`src/pages.rs`）が二重待ちでデッドロックしないよう、待機グラフを単純に保つ。
- 予算は `OronoConfig` に追加する場合は `#[non_exhaustive]` と `with_*` セッターの既存流儀に従い、非破壊にする。既定値を変える場合は出力ではなく並列度・性能にのみ影響することを計測で示す。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "RECOGNIZER_INFLIGHT_BUDGET_BYTES\|to_rgb8()\|recognize_pages_with" src/recognize/mod.rs src/pages.rs src/lib.rs
sed -n '190,260p' src/pages.rs
```

確認済み（2026-12-17）: 未実装。
- ページ内の予算は `src/recognize/mod.rs:40-48` の `RECOGNIZER_INFLIGHT_BUDGET_BYTES` / `RECOGNIZER_RETAINED_BUDGET_BYTES`（各 256 MiB）で、エンジン/ページ間では共有されない。
- `src/pages.rs:191-259` の `recognize_pages_with` はページごとに worker スコープを回し、`self.recognize_shared` を呼ぶ。ページ画像の同時保持は concurrency で制限されるが、RGB8 変換後バッファや検出・認識作業領域の合計は制限しない。
- `src/lib.rs:382-397` の `recognize_shared` が `image.to_rgb8()` を呼ぶ。
- 既存の単一ページ上限は `src/detect/mod.rs:22-46`（`MAX_INPUT_SIDE` / `MAX_INPUT_PIXELS`）。

### 実装手順
1. まず PBI-100/103/105 完了後の代表ページ（大・中・小）で同時実行時ピーク RSS を計測し、予算値と既定 concurrency の妥当性を決める。
2. 予約機構を純粋な内部型として設計・単体テストする（テスト用に小さい予算を注入可能にする）。
3. `OronoOcr` に共有予算を持たせ、ページ認識の入口で `PreparedPage` 生成前に予約を取得する。
4. 既存の `recognize_pages` / `recognize_pages_with` / `recognize_shared` の契約テストと出力不変性テストを実行し、計測を記録する。

### 落とし穴
- 単一ページの推定確保量が予算を超える場合に永久待機しない。既存の `inflight_window` と同じ「最低 1 件は実行させる」原則に合わせる。
- Condvar 待機は偽起床（spurious wakeup）を考慮し、ループで条件を再確認する。Mutex ポイズン時も回復してロックを継続する。
- ページの `Break` 処理と worker の permit 待ちがあるため、予約待機を worker 内で行うと他ページの完了待ちと絡む。予約取得の位置と解放タイミングを図示してから実装する。
- 予算導入で並列度が下がると速度は悪化し得る。既定値を性能優先にするかメモリ優先にするかを計測と利用者契約で決め、CHANGELOG に明記する。
- 公開 API 追加を伴う場合は 0.2 系の非破壊変更ルールに従う。

## Definition of Done
- [x] 再開条件（PBI-100/103/105 完了と計測、予算値・方式の決定）を満たしている
- [x] 全 BDD シナリオが自動テストとして実装されパスする
  - 大きな 2 枚が予算を超えない: `page_budget_serializes_pages_that_do_not_fit_together` / `page_budget_allows_pages_that_fit_together`
  - 単一ページ超過は単独実行: `oversized_pages_run_alone_under_a_small_budget` / `oversized_request_takes_the_whole_budget_and_serializes`
  - 結果と公開 API 不変: 既存ページ API テストと `results_preserve_input_order_and_match_serial`
- [x] 予約の RAII 解放・panic 安全・デッドロック防止がテストで固定されている（`reservation_is_released_when_dropped_during_unwind`、`page_budget_is_released_after_a_worker_panic`、`concurrent_reservations_never_exceed_capacity_or_leak`）
- [x] 出力不変性と既存ページ API テスト、必須チェックが通る
- [x] 計測結果と既定値の根拠が `docs/eval/` に記録されている
- [x] コードレビュー完了（全 feature 組み合わせの clippy `-D warnings`、全テスト、diff セルフレビュー）
- [x] ドキュメント（rustdoc / CHANGELOG）更新済み

## 実装記録（2026-12-23）

- 新規 `src/page_budget.rs`: 推定式 `estimated_page_bytes`、`PageBudget`、`PageReservation`。単体テストで境界（ちょうど、不足、超過単一、起床、unwind 解放、8 スレッド反復）を固定。
- `OronoConfig::page_memory_budget_bytes`（既定 `None`、`Some(0)` は `InvalidConfig`）と `with_page_memory_budget_bytes` を追加。公開 API は非破壊の追加のみ。
- `OronoOcr` が `PageBudget` を保持し、ページ画像を準備する 3 入口で予約。`recognize_pages` は `recognize_shared` 経由で予算を共有する。
- 実測（3600x4800 x4、concurrency 4、release、tract）: 上限なし 1059.5 MiB / 1039 ms → 370 MiB 予算 548.7 MiB / 1549 ms。直列は 551.3 MiB / 1571 ms。出力は全条件で一致。詳細は `docs/eval/2026-12-23-pbi110-page-memory-budget.md`。
- 検証: `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（326 passed / 28 ignored）、`cargo test --doc`（6 passed）、`--no-default-features` / `--features ort` / `--no-default-features --features ort` / `--features download` の `cargo check`。
