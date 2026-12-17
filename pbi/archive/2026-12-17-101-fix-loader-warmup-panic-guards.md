# PBI: モデル読み込みと warmup の panic を全経路で OronoError に変換する

## ユーザーストーリー
長時間動くサービスに組み込む開発者として、壊れたモデルファイルやバックエンドの内部 panic が呼び出し元プロセスを巻き込んで unwind しないでほしい。CPU が 1 コアの環境では `load_models` の直列経路が panic を変換せず、`warmup` の recognizer 呼び出しも panic ガード外だからだ。

## ビジネス価値
- モデル読み込み・ウォームアップの失敗をすべて `OronoError`（`BackendInit` / `Inference`）として呼び出し側で扱えるようにする。
- 並列・直列のどちらでも同じエラー分類になり、単一コア・コンテナ環境での挙動差をなくす。
- 出力や公開 API は変更しない。

## 優先度
- 順位: 2 / 12
- RICEスコア: 2.70（Reach=3 / Impact=1 / Confidence=0.9 / Effort=1 SP）
- 根拠: 1 SP で閉じる堅牢性修正。並列経路には既に panic 変換テストがあり、直列経路と warmup の穴を同じ方針で埋められる。

## BDD受け入れシナリオ

```gherkin
Scenario: 単一コア相当の直列読み込みでもローダーの panic が BackendInit になる
  Given モデルローダーが panic する
  And load_models が parallel=false で呼ばれる
  When バックエンドを初期化する
  Then panic は unwind せず、panic メッセージを含む BackendInit が返る

Scenario: warmup 中の recognizer panic が Inference エラーになる
  Given recognizer 実行時に panic するモックバックエンドがある
  When warmup を実行する
  Then 呼び出し元は panic せず、panic メッセージを含む OronoError::Inference を受け取る

Scenario: 正常な読み込みと warmup の挙動は変わらない
  Given 正常なローダーとモックバックエンドがある
  When 初期化と warmup を実行する
  Then 従来どおり成功し、検出器・認識器の呼び出し順も変わらない
```

## 受け入れ基準
- [x] `load_models` の `if !parallel` 経路でも各ローダーの panic を `catch_unwind` 系ヘルパで捕捉し、`BackendInit` に panic メッセージを含めて変換する
- [x] detector → vertical → horizontal の順で最初の失敗を返す契約を並列・直列の両方で維持する
- [x] `OronoOcr::warmup` の recognizer 呼び出し（detector は既存の `run_detector_guarded`）も panic を `OronoError::Inference` に変換する
- [x] `warmup` の detector/vertical/horizontal の処理順と、`WARMUP_FRAMES` の形状は変更しない
- [x] 非文字列 panic payload の扱いが既存 `panic_message` 方針と一致する
- [x] 公開 API・成功時の戻り値・既存テスト結果は変更しない

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- モック backend で `warmup` が panic する場合に、公開 API 経由で `OronoError::Inference` が返ることを確認する。
- 既存の `from_backend` / `recognize` のモック e2e が通ることを確認する。

### 統合テスト
- `load_models_turns_a_panicking_loader_into_a_backend_error` を `parallel in [false, true]` の両方で表駆動に拡張する。
- 複数ローダーが panic / Err を混在させたときに、両モードで最初の失敗順が一致することを確認する。

### 単体テスト
- `warmup` の recognizer panic を再現するモック backend テストを追加する。
- `catch_with` の非文字列 payload テストは既存のものを利用する。

## 実装アプローチ
- **Red**: `parallel=false` で panic するローダーのテストと、warmup で recognizer が panic するテストを追加して失敗を確認する。
- **Green**: `src/parallel.rs` の `catch_with` / `labelled_panic_message` を再利用して直列経路と warmup をガードする。
- **Refactor**: 並列・直列で同じ変換ヘルパを使うように整理し、ラベル文言を揃える。

## 見積もり
1 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。
- `AssertUnwindSafe` を使う場合は、panic 後に部分状態を観測しないこと（既存 `parallel::catch_with` と同じ契約）をコメントに残す。
- `warmup` は detector で `crate::backend::run_detector_guarded` を既に使っている。recognizer も同様のガード付きヘルパにするか `catch_with` を使う。
- tract の `load_models` は並列時に `loader_result` で panic を `BackendInit` に変換済み。直列時だけ挙動が異なる。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "fn load_models\|if !parallel\|fn loader_result" -A30 src/backend/tract.rs
grep -n "pub fn warmup" -A25 src/lib.rs
```

確認済み（2026-12-17）: 未実装。
- `src/backend/tract.rs:553-580` の `load_models` は `if !parallel { return Ok((detector()?, vertical()?, horizontal()?)); }` で直列時は panic を捕捉しない。
- 並列時は `scope.spawn` + `loader_result` が panic を `BackendInit`（`"model loading thread panicked: ..."`）へ変換している。
- 既存テスト `load_models_turns_a_panicking_loader_into_a_backend_error`（`src/backend/tract.rs:1891` 付近）は `parallel=true` のみを検証している。
- `src/lib.rs:343-357` の `warmup` は detector を `run_detector_guarded` で呼ぶが、認識器は `src/lib.rs:351` で `self.backend.run_recognizer(...)` を直接呼んでいる。

### 実装手順
1. 直列 `load_models` の panic テスト（`parallel=false`）と warmup recognizer panic のモックテストを追加して失敗を確認する。
2. `load_models` の直列経路の各呼び出しを `crate::parallel::catch_with("model loading thread panicked", ...)` 等で包み、`BackendInit` へ変換する。並列経路のラベルと揃える。
3. `warmup` の recognizer 呼び出しを panic ガード付きにする（例: `run_recognizer_guarded` を `backend/mod.rs` に置く、または `catch_with("recognizer panicked", ...)`）。戻り値は `Result<..., OronoError>` のまま。
4. 既存テストを両モードに拡張し、非文字列 payload の扱いも確認する。

### 落とし穴
- `catch_with` は `Result<T, OronoError>` をそのまま返すため、`T` が `Result<_, OronoError>` の場合は `unwrap_or_else(Err)` のパターンで二重 Result を平坦化する（`run_detector_guarded` と同じ）。
- 直列経路で `detector` の panic を捕捉しても、vertical/horizontal を実行してから返さないこと。従来の「最初の失敗で即座に返す」順序を守る。
- `warmup` のエラー種別を既存の detector ガード（`Inference`）と揃える。呼び出し側の既存 match を壊さない。
- この PBI で公開エラー型の整理（PBI-95）には踏み込まない。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] 単一コア相当の直列経路と warmup に panic ガードのテストがある
- [x] 既存テスト・必須チェックが通る
- [x] コードレビュー完了
- [x] ドキュメント（コメント / CHANGELOG 必要時）更新済み
