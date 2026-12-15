# PBI: 認識バッチ計画を純関数へ切り出し、ルビ除外の適用を共有する

## ユーザーストーリー
メンテナとして、認識の前処理・バッチ計画・予算判定をバックエンドや画像なしでテストできるようにしたい。現在 `recognize_lines_with_budget` が入力検証からルビ除外、グレースケール化、グループ化、チャンク分割、メモリ予算、パッキング、推論、デコード、結果組立までを 1 関数で抱えており、バッチ方針を変えるたびに I/O とデコード経路を読み直す必要があるからだ。またルビ除外の適用コードが検出側と認識側に別々に書かれている。

## ビジネス価値
- バケット幅・チャンク分割・予算境界の変更を、純粋な計画ロジックのテストで安全に検証できる。
- 行ごとのバケット幅、混在長グループの扱い、単一行チャンクのバケット幅維持（ADR 0003）を、偽バックエンドなしで回帰テストできる。
- ルビ除外の挙動を検出・認識の両経路で 1 つの実装に揃え、将来のルール変更を 1 箇所で済ませられる。
- 公開 API と認識結果は変えない。

## 優先度
- 順位: 6 / 10
- RICEスコア: 0.28（Reach=2 / Impact=1 / Confidence=70% / Effort=5 SP）
- 根拠: 今後のバッチ・予算変更の安全性に効く内部リファクタリング。緊急の不具合修正ではないため、影響度・確信度は控えめ。

## BDD受け入れシナリオ

```gherkin
Scenario: 入力から同じバッチ計画が得られる
  Given フレーム長が同じ・近い行と混在長の行を含むページがある
  When 認識バッチ計画を生成する
  Then 生成される (orientation, frames, 行のまとまり) は変更前の推論呼び出し列と同じになる

Scenario: 予算超過は推論前に拒否される
  Given 1 行分の保持メモリ予算すら満たさない予算がある
  When 認識を実行する
  Then バックエンドは呼ばれず BudgetExceeded が返る

Scenario: ルビ除外が検出と認識の両経路で同じ結果になる
  Given ルビ行を含む縦書きの行集合と exclude_ruby_lines = true がある
  When 検出と recognize_detected を同じ幾何ルールで実行する
  Then どちらの経路でも同じルビ行が除外される
```

## 受け入れ基準
- [ ] バッチ計画（行のグループ化、チャンクサイズ、バケット幅 `frames`、単一行チャンクのバケット幅維持、mixed グループの非分割条件、inflight 窓計算）を、`DynamicImage` や `InferenceBackend` に依存しない純粋な型・関数へ切り出す
- [ ] 計画結果は「元の行 index のまとまり・orientation・バケット frames」を持ち、クロップの元フレーム数はデコード時の CTC prefix に引き続き使う
- [ ] `recognize_lines_with_budget` は「検証 → クロップ → 計画 → パック・推論 → デコード → 組立」のオーケストレーションに縮小し、`#[allow(clippy::too_many_arguments)]` なしで読める構造にする（テスト用に予算注入する関数は維持してよい）
- [ ] ルビ除外の行フィルタ適用を `crate::ruby` の共有ヘルパに集約し、`src/detect/mod.rs` と `src/recognize/mod.rs` の両方から同じ関数を使う（幾何判定の `keep_flags` は変更しない）
- [ ] 既存の出力不変性・バケット・予算・入力順テストがすべてそのままパスする
- [ ] 公開 API は変更しない

## テスト戦略（t_wadaスタイル）

### 単体テスト（純粋な計画ロジック）
- 全行同一長・端数チャンク・混在長グループ・縦横混在・`max_batch_size` 違い・`parallelism` 違い・`exact_frame_width` 有効/無効について、計画結果の `(orientation, frames, members)` を表駆動で固定する。
- `retained_budget` の境界（1 行分ちょうど、1 バイト不足、複数行での切り詰め、オーバーフロー）で `BudgetExceeded` またはチャンク縮小になることを確認する。
- 1 行チャンクでも必ずグループのバケット幅を使うこと（ADR 0003）をテストで固定する。
- ルビ共有ヘルパについて、除外対象・非対象・冪等性の既存 `src/ruby.rs` テストを維持しつつ、検出側・認識側の適用テストが同じヘルパーを通ることを確認する。

### 統合テスト（既存の偽バックエンド）
- `src/recognize/mod.rs` の `RecordingBackend` / `ContentAddressedBackend` を使う既存テスト（出力不変性、バッチ形状、予算、行順、エラー文脈）を維持する。
- `src/detect/mod.rs` のルビ除外テストと `src/recognize/mod.rs` の `exclude_ruby_lines_drops_ruby_before_recognition` が通ることを確認する。

## 実装アプローチ
- **Red**: 新しい純粋計画関数のシグネチャに対して、既存テストが期待しているバッチ形状・members・予算境界のテストを先に書く（未実装のためコンパイル失敗）。
- **Green**: 既存 `recognize_lines_with_budget` の計画部分をそのまま移し、テストを通す。挙動は変えない。
- **Refactor**: オーケストレーション関数の残余を整理し、ルビフィルタ適用を `crate::ruby` の共有関数へ移動。重複コードと `too_many_arguments` allow を削除する。

## 見積もり
5 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。
- 既存のテスト用エントリポイント `recognize_lines_with_budget` は予算を注入するテストに使われているため、分割後も同等のテスト容易性を維持する。公開 API には出さない。
- `frames`（バケット後の幅）と `crop.frames`（元のフレーム数）を混同しない。CTC デコードは元のフレーム数で prefix を切る。
- ルビ除外は検出済み行集合に対して計算され、除外後の集合で再計算しても同じ結果（冪等）になる前提を崩さない。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "fn recognize_lines_with_budget\|too_many_arguments\|let mut groups\|let mut batch_jobs\|let inflight" src/recognize/mod.rs
grep -n "keep_flags" src/detect/mod.rs src/recognize/mod.rs src/ruby.rs
```

確認済み（2026-12-15）: `src/recognize/mod.rs:253-478` に 1 つの大きな関数があり、`253` 行目に `#[allow(clippy::too_many_arguments)]` がある。検証 `264-286`、ルビ除外 `287-301`、グレースケール化・クロップ `302-314`、グループ化 `318-335`、チャンク・予算計画 `336-371`、リクエスト構築・推論 `373-399`、出力検証・デコード `401-464`、結果組立 `466-477` が混在。ルビ除外の適用は `src/detect/mod.rs:113-122` と `src/recognize/mod.rs:287-298` に別々に存在する。

### 実装手順
1. 既存の期待バッチ形状を `src/recognize/mod.rs` のテストから洗い出す（`chunk_composition_keeps_text_for_full_partial_and_mixed_chunks`, `exact_grouping_keeps_each_lines_true_frame_count`, `single_line_chunks_use_the_bucket_width_without_changing_text` など）。
2. `PlannedBatch` / グループ型と純粋関数 `plan_batches` を追加し、同じ期待値をテストで固定する。
3. `recognize_lines_with_budget` を「計画を呼び、パック・推論・デコードする」形へ置き換える。テスト用の予算注入経路を維持する。
4. ルビ除外の適用を `crate::ruby` の共有関数（例: `retain_non_ruby(items, ...)` または `filter_lines`）に集約し、検出側・認識側を置き換える。
5. 既存の全認識・検出テストと必須チェックを実行する。

### 落とし穴
- 混在長グループで行数が並列度以下の場合は分割せず 1 バッチにまとめる既存ルールを変えない。
- 端数チャンクの単一行も含め、すべてのチャンクがグループのバケット幅を使う（ADR 0003）。「単一行だから元の幅」に戻さない。
- `batch_jobs` を作る時点で `max_items_within_budget` による切り詰めと `request_retained_bytes` の検証が二重に効いている。どちらのエラー条件も落とさない。
- ルビ除外を幾何判定ごと書き直さない。抽出するのは「keep_flags を適用して行を残す」部分だけにする。
- テストの `RecordingBackend` はバッチ内スロット番号に依存するトークンを返すため、計画の members 順を変えるとテスト結果が変わる。行順・チャンク順を維持する。

## Definition of Done
- [ ] 全 BDD シナリオが自動テストとしてパスする
- [ ] 計画ロジックがバックエンド・画像なしでテストされている
- [ ] ルビ除外の適用が 1 実装に集約されている
- [ ] 既存の出力不変性テスト・必須チェックが通る
- [ ] コードレビュー完了
- [ ] リファクタリング完了
