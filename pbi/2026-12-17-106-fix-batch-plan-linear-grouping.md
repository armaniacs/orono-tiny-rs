# PBI: `plan_batches` のグルーピングを線形時間にし、形状ごとの初出順を保つ

## ユーザーストーリー
大量の検出行を `recognize_detected` に渡す利用者として、バッチ計画のコストを行数に対して線形に保ってほしい。現在 `plan_batches` は行ごとに `groups.iter_mut().find(...)` で既存グループを線形探索しており、行数に対して O(n²) になっているからだ。

## ビジネス価値
- 行数が多いページ・大量行を渡す呼び出しでバッチ計画の CPU 時間を削減する。
- バッチ順序（形状グループの初出順）とメンバー順、出力順を完全に維持する。
- 公開 API・バッチ構成・メモリ予算の挙動は変更しない。

## 優先度
- 順位: 7 / 12
- RICEスコア: 1.35（Reach=3 / Impact=0.5 / Confidence=0.9 / Effort=1 SP）
- 根拠: 通常ページでは行数が少なく影響は限定的だが、1 SP で純粋関数の内部実装だけを置き換えられ、既存テストで等価性を固定できる。

## BDD受け入れシナリオ

```gherkin
Scenario: 大量行でもバッチ計画が入力順とグループ初出順を保つ
  Given 向きとフレームバケットの異なる 1,000 行の入力がある
  When plan_batches を実行する
  Then 生成されるバッチ列とメンバー順は従来実装と完全に一致する

Scenario: 同じ形状の行が混在しても mixed 判定と並列分割は変わらない
  Given 同じバケット内に元フレーム数の異なる行が混在する
  When plan_batches を実行する
  Then mixed グループの 1 バッチ化条件と、同長グループの並列分割結果は従来と一致する

Scenario: 予算超過・バッチサイズ上限のエラー挙動は変わらない
  Given 予算や max_batch_size を超える条件がある
  When plan_batches を実行する
  Then 従来と同じ BudgetExceeded / バッチ分割結果になる
```

## 受け入れ基準
- [ ] `plan_batches` のグループ探索を、順序を保持する連想構造（例: `HashMap<(Orientation, usize), usize>` でグループ index を引く）に置き換え、O(n²) の線形探索を除去する
- [ ] グループのベクタ順は初出順、`members` は入力順を維持する
- [ ] `mixed_frames` 判定、`parallel_chunk_size`、`chunk_size`、`BudgetExceeded` 判定、`inflight` 計算を変更しない
- [ ] 既存の計画テストに加え、複数グループ・混在長・大量行で従来実装と `BatchPlan` が一致することを固定する
- [ ] `Orientation` は既に `Hash` を実装しているため公開型の変更は不要
- [ ] 追加依存なし

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- モック backend を使った `recognize_detected` の既存テストで、出力順・バッチ呼び出し順が変わらないことを確認する。

### 統合テスト
- `recognize_lines` 系の既存テスト（バケット・exact width・並列度違いの出力不変性）が通ることを確認する。

### 単体テスト
- `plan_batches` の既存テストに、異なる `(orientation, frames)` グループが複数混在するケースと多数行ケースを追加し、期待されるグループ順・バッチ順を明示的に検証する。
- 必要ならテスト内に旧 O(n²) 実装の参照関数を置き、ランダムな入力で `BatchPlan` が一致することを確認する。

## 実装アプローチ
- **Red**: グループ初出順・混在ケースを固定する回帰テストを追加する（現状でも通るテストだが、リファクタリング後の契約を固定する）。
- **Green**: グループ検索を HashMap による index 引きに置き換える。
- **Refactor**: グルーピング処理を小さなヘルパへ切り出し、可読性を上げる。アルゴリズム以外の分岐は変えない。

## 見積もり
1 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。
- `Orientation` は `#[derive(Hash)]` 済み（`src/types.rs`）。新規依存・公開型変更は不要。
- ハッシュマップは「キー→groups の index」だけに使い、グループ順の反復には使わない。`HashMap` の反復順に依存すると出力順が変わるので注意。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "let mut groups\|groups.iter_mut().find\|fn plan_batches" -A30 src/recognize/mod.rs
```

確認済み（2026-12-17）: 未実装。
- `src/recognize/mod.rs:197-267` の `plan_batches` が `let mut groups: Vec<((Orientation, usize), Vec<usize>, bool)> = Vec::new();` を用意し、`:212` で `groups.iter_mut().find(|(k, _, _)| *k == key)` を各行で実行している。
- グループの初出順で `batches` を組み立て、`chunks` ごとに `PlannedBatch` を作る。`inflight` は最悪リクエストの `estimated_request_bytes` から算出する。
- 既存のバッチ計画テストは `src/recognize/mod.rs` のテストモジュールにある。

### 実装手順
1. 複数グループ・混在長・多数行の回帰テストを追加する。
2. `HashMap<(Orientation, usize), usize>`（キー→`groups` の index）を追加し、`Entry` 的に検索・挿入する。
3. `mixed_frames` 判定は既存どおり `members.first()` の元フレーム数と比較する。
4. 既存の `plan_batches` テスト・出力不変性テストを実行する。

### 落とし穴
- `HashMap` をイテレートして `batches` を作らない。必ず `groups` の `Vec` を初出順に回す。
- `Orientation` と `frames` のタプルキーを間違えない（`grouping.frames(frames)` 後の値を使う）。
- `mixed_frames` フラグの更新条件を変えない。最初のメンバーと比較する既存仕様を維持する。
- 予算計算（`max_items_within_budget` / `request_retained_bytes`）やエラーメッセージはこの PBI では変更しない。

## Definition of Done
- [ ] 全 BDD シナリオが自動テストとして実装されパスする
- [ ] `plan_batches` から O(n²) の線形探索が除去されている
- [ ] 既存の出力不変性・バッチ計画テストと必須チェックが通る
- [ ] コードレビュー完了
- [ ] ドキュメント（コメント必要時 / CHANGELOG 必要時）更新済み
