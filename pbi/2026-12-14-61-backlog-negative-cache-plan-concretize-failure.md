# PBI: plan concretize 失敗の再試行コストを抑える

## ユーザーストーリー
ライブラリ利用者として、特殊な形状の行が続いても認識が遅くならないでほしい、なぜなら `cached_recognizer_plan` は `concretized_plan` のエラーを握りつぶし、失敗した形状を毎回 concretize と最適化からやり直すから。

## ビジネス価値
- フォールバック経路を通る形状が連続するページで、毎回の concretize 失敗に伴う無駄な最適化を避ける。
- ただし実モデルで concretize が失敗する形状は未観測のため、優先度は Low の backlog とする。

## BDD受け入れシナリオ

```gherkin
Scenario: concretize が失敗した形状は再試行されない
  Given 特定の (orientation, batch, frames) で concretize が失敗する
  When 同じ形状で run_recognizer を 2 回呼ぶ
  Then concretize は 1 回しか試行されず、2 回目はフォールバックで認識される

Scenario: 失敗の記録は容量を使い切らない
  Given 失敗した形状を記録する
  Then 記録数は上限付きで、成功した plan の LRU を押し出さない
```

## 受け入れ基準
- [ ] 失敗形状の記録（上限付き）を `TractBackend` に持つ
- [ ] 2 回目以降の同形状で concretize が呼ばれないことをテストで示す
- [ ] 認識結果（フォールバック経路）が変わらない
- [ ] `PlanCacheStats` の miss 計測と整合する

## テスト戦略（t_wadaスタイル）

### 単体テスト
- concretize を差し替え可能にし、失敗を返す形状で呼び出し回数を数える。

## 実装アプローチ
- **Red**: 失敗形状で concretize が 2 回呼ばれることを示すテスト。
- **Green**: 失敗キーの有界集合を追加する。
- **Refactor**: 成功キャッシュと失敗記録の責務を `BoundedCache` の周辺で整理する。

## 見積もり
2 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-45
- 事実と推測を混ぜない。concretize が実際に失敗する形状が実モデルで存在するかを先に確認する。存在しなければ着手しない。
- 失敗が一時的（メモリ不足など）な場合に永続的に無効化しない設計が必要。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "fn cached_recognizer_plan" -A10 src/backend/tract.rs
```

確認済み（2026-12-14）: `let _ = self.concretized_plan(...)` でエラーを破棄し、失敗は記録されない。

### 落とし穴
- エラーを破棄しているため、失敗の原因がログにも残らない。

## Definition of Done
- [ ] 全 BDD シナリオが自動テストとしてパスする
- [ ] コードレビュー完了
- [ ] ドキュメント更新済み
