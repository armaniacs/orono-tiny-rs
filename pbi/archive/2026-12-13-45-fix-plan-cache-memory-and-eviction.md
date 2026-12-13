# PBI: plan cache のメモリ実測と eviction 方針の再検討

## ユーザーストーリー
ライブラリ利用者として、plan cache が常駐メモリをどれだけ使うか把握した上で eviction 方針を決めてほしい、なぜなら容量を 16 から 32 に増やしても FIFO の「容量超過で全 miss」の崖を右へずらすだけで、plan 1 件あたりのメモリも未測定のままでは容量 32 の根拠を数値で示せないから。

## ビジネス価値
- plan 32 件充填時の常駐メモリ増分が数値化され、容量 32 の妥当性を判断できる（`docs/adr/0002-plan-cache-capacity.md` に追記）。
- 容量超過時もヒット率が 0 に崩壊しない方針（LRU/CLOCK 等）をテストで固定でき、長寿命プロセスの性能が安定する。
- 未測定事項を「測定済み」と書かない規律（AGENTS.md の事実と推測を混ぜない）を保てる。

## BDD受け入れシナリオ

```gherkin
Scenario: 32 plan を充填したときの常駐メモリが記録される
  Given ORONO_MODELS_DIR に公式モデルがある
  When 合成31行頁と縦横混在頁を認識して plan cache を32件まで充填する
  Then 充填前後の RSS が計測され ADR 0002 に数値（または概算）が追記される

Scenario: ホットなキー集合は単発キーの挿入で追い出されない（LRU 採用時）
  Given 容量4の plan cache
  When A,B,C,D,A,B,C,E の順に参照する
  Then 続く A,B,C の参照は全てヒットする
  And 旧FIFOでは A が追い出されて miss になっていたことが比較コメントとして残る

Scenario: 純粋な循環スキャンは LRU でも容量超過で全 miss になる
  Given 容量4の plan cache
  When 5キーを2周アクセスする
  Then 2周目の miss は5件である（LRU は循環スキャンを救わない）
  And この事実がテストとコメントに記録される

Scenario: 既存の縦横混在頁の2回目 miss 0 が維持される
  Given 縦横混在62行の合成頁
  When 同じ頁を2回認識する
  Then 2回目の miss は0のままである
```

## 受け入れ基準
- [x] plan 32 件充填時の RSS 増分（または plan 1 件あたりの概算）が計測され ADR 0002 に記録されている（約 0.4〜0.5 GiB、上限推定）
- [x] ホットセット + 単発キーのアクセス列で、LRU が FIFO より多くヒットすることを単体テストで固定している（純粋な循環スキャンは LRU でも全 miss になる事実もテストで記録する）
- [x] 既存の `#[ignore]` 実モデルテスト `second_pass_over_more_keys_than_old_capacity_does_not_thrash` が引き続き通る（distinct keys=32, pass2 misses=0）
- [x] 常駐メモリの見積もり（上限）が ADR と `MAX_PLAN_CACHE_ENTRIES` の doc に書かれている
- [x] 測定していない数値を「測定済み」と書いていない

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- `#[ignore]` 実モデルテストで充填前後の RSS を `println!` する（assert はせず記録し、ADR へ転記する）。

### 統合テスト
- `mixed_page()` を 2 回認識し、2 回目の miss 0 を確認（既存テストの拡張）。
- ホットセット + 単発キーのアクセス列を 2 周させ、LRU のヒット数を記録する（FIFO との比較コメント付き）。
- 純粋な循環スキャン（容量+1 キー）が LRU でも全 miss になることを、誤った期待を残さないためにテストで固定する。

### 単体テスト
- `BoundedCache` の LRU 化: 循環アクセスでヒットが残る／`get` で recency が更新される／容量 1 の境界。
- 既存の FIFO 特性テストは「旧挙動の記録」として残すか、LRU の期待値テストに置き換える。

## 実装アプローチ
- **Outside-In**: 計測（記録）→ 循環アクセスの統合テスト（Red）→ `BoundedCache` の単体テスト（Red）→ LRU 実装（Green）→ ADR 更新。
- **Red-Green-Refactor**: 各層で TDD。
- **リファクタリング**: recency 更新のための API 変更（`get(&mut self)`）を `src/backend/tract.rs` 内に閉じる。

## 見積もり
5 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-42（容量 32 化、実装済み）
- テスタビリティ: `PlanCacheStats` は `cfg(test)` のまま。LRU 化で `BoundedCache::get` が `&mut self` になっても呼び出し元 `concretized_plan` は `&mut self` なので影響は `src/backend/tract.rs` 内に閉じる。
- 非機能要件: 常駐メモリ。`SharedPlan = Arc<TypedRunnableModel>` を 32 件保持すると数百 MB に達し得る。測定なしの容量増を避ける。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "MAX_PLAN_CACHE_ENTRIES\|struct BoundedCache\|type SharedPlan" src/backend/*.rs
```

確認済み（2026-12-13）:
- 容量は `src/backend/mod.rs:82` の `MAX_PLAN_CACHE_ENTRIES = 32`。
- `BoundedCache` は `src/backend/tract.rs:48` の FIFO（`HashMap` + `VecDeque`）。`get` は recency を更新しない。
- `SharedPlan = Arc<TypedRunnableModel>`（`src/backend/tract.rs:90`）。
- plan サイズの測定は未実施で、ADR 0002 の「未実施・未検証」に明記済み。

### 実装手順
1. `#[ignore]` 計測テストで RSS を前後比較して出力し、値を ADR に転記する。
2. ホットセット + 単発キーのアクセス列を LRU 前提の期待値でテスト化する（Red）。
3. `BoundedCache` を LRU 化する（`get` で move-to-back。新しい依存を足さず `HashMap` + `VecDeque` で実装可）。
4. ADR 0002 にメモリ測定と方針を追記する。

### 落とし穴
- 実モデルテストは `#[ignore]`。計測していない数値を「測定済み」と書かない（AGENTS.md）。
- macOS の RSS は `getrusage` の peak しか簡単には取れない。前後差を見るならプロセス全体の peak 比較であることを ADR に明記する。
- `get(&self)` のまま recency を更新しようとして `Cell`/`RefCell` を導入すると `Sync` 制約と衝突し得る。`&mut self` 化が最小。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする（計測系は記録として残す）
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（ADR 0002）
