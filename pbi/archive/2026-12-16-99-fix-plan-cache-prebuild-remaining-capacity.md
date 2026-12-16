# PBI: tract の plan 事前構築をキャッシュの残り容量の範囲に収める

## ユーザーストーリー
`plan_cache_capacity` を有効にした tract 利用者として、ページ処理中の事前 plan 構築が既存キャッシュを追い出さないようにしてほしい。現在 `prebuild_missing_plans` はキャッシュの残り容量ではなく総容量で切り詰めるため、キャッシュが一部埋まっている状態では同じ呼び出しで使う既存 plan を LRU で追い出す可能性があるからだ。

## ビジネス価値
- キャッシュが部分的に埋まっている場合に、不要な追い出しと直後の再構築を避ける。
- `prebuild_missing_plans` のコメントにある「同じ呼び出しで必要な plan を追い出さない」不変条件を実装と一致させる。
- 出力・公開 API・エラー挙動は変更しない。

## 優先度
- 順位: 1 / 3
- RICEスコア: 2.70（Reach=3 / Impact=1 / Confidence=0.9 / Effort=1 SP）
- 根拠: 1 関数の境界条件修正で閉じ、既存の LRU 契約に沿った再現可能な不具合。修正後は境界表テストで固定できる。

## BDD受け入れシナリオ

```gherkin
Scenario: キャッシュが一部埋まっていても事前構築は残り容量だけを使う
  Given plan cache の容量が 2 で、既存 plan が 1 つ入っている
  And 未キャッシュの shape が 2 つある
  When run_recognizer_batches が事前構築を試みる
  Then 残り容量は 1 なので事前構築フェーズでは計画を構築せず、事前構築による既存 plan の追い出しも起きない（直列経路での挿入は従来どおり LRU 追い出しを行う）

Scenario: 空のキャッシュでは従来どおり容量まで事前構築される
  Given plan cache の容量が 2 で、キャッシュが空である
  And 未キャッシュの shape が 2 つある
  When 事前構築を行う
  Then 2 つの shape が構築され、キャッシュに 2 エントリ入る
```

## 受け入れ基準
- [x] `BoundedCache::len` をテスト専用から通常の crate 内メソッドへ変更し、事前構築が現在のキャッシュ長を取得できるようにする
- [x] `prebuild_missing_plans` の切り詰め数を `capacity.saturating_sub(cache.len())` に基づく空きスロット数にする
- [x] 空きスロット計算の境界表テスト（容量 0・空・満杯・一部使用）を追加する
- [x] キャッシュが空のときの既存事前構築挙動と plan の LRU 挙動を変えない
- [x] 公開 API・出力・エラー文言は変更しない
- [x] 既存テストと必須チェックが通る

## テスト戦略（t_wadaスタイル）

### 単体テスト
- `prebuild_slots(cached, capacity)` の表駆動テストで、容量 0・空・一部使用・満杯・容量超過を確認する。
- 既存の `BoundedCache` の LRU / 容量 1 テストと、実モデルを使う `#[ignore]` の事前構築テストを維持する。

### 統合
- `cargo test` / `cargo test --features ort --lib backend::`（tract の単体・モック）で既存の `run_recognizer_batches` 経路を確認する。

## 実装アプローチ
- **Red**: `prebuild_slots` の境界表テストを追加する。
- **Green**: `prebuild_missing_plans` の切り詰めを空きスロット数に変更する。
- **Refactor**: `BoundedCache::len` を通常メソッドにし、コメントと実装の不変条件を揃える。

## 見積もり
1 ストーリーポイント

## 技術的考慮事項
- 依存関係: なし。
- 空きスロットが 1 未満（または不足分が 2 未満）の場合は従来の `if missing.len() < 2 { return Vec::new(); }` により事前構築をスキップし、直列経路に任せる。
- 実モデルがなくてもテストできるよう、切り詰め計算を純粋関数 `prebuild_slots` に切り出す。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "missing.truncate\|prebuild_missing_plans" -A25 src/backend/tract.rs
```

確認済み（2026-12-16）: 変更前は `src/backend/tract.rs` の `prebuild_missing_plans` 内で `missing.truncate(self.plan_cache_capacity)` としており、`cache.len()` を考慮していなかった。現在は `prebuild_slots(cache.len(), self.plan_cache_capacity)` を使用している。

### 実装手順
1. `BoundedCache::len` の `#[cfg(test)]` を外し、`prebuild_slots` を追加する。
2. `prebuild_missing_plans` の `truncate` を `prebuild_slots(...)` の結果に置き換える。
3. 境界表テストを追加し、既存の plan cache / 事前構築テストと合わせて実行する。

### 落とし穴
- `plan_cache_capacity == 0` のとき `plan_cache_for` は `None` を返してキャッシュを作らず、非 0 のときは `BoundedCache::new` が `capacity.max(1)` で下限を取る。`prebuild_slots` はどちらでも 0 以下にならないよう `saturating_sub` を使う。
- 未構築キーの重複除外と、失敗時の直列経路フォールバックは変えない。

## Definition of Done
- [x] 全 BDD シナリオが自動テストで固定されパスする
- [x] 既存キャッシュを追い出さない残り容量計算になっている
- [x] 既存の事前構築・LRU テストと必須チェックが通る
- [x] コードレビュー完了
- [x] ドキュメント（CHANGELOG）更新済み
