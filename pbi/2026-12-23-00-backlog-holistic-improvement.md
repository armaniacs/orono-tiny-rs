# 2026-12-23 大局的コード改善ラウンド（holistic-code-improvement）

出所: `holistic-code-review` によるコードベース全体レビュー（DRY / SoC / 拡張性 / 堅牢性、2026-12-23）。
レビュー報告書の改善テーマ TOP 5 を 20 の実行可能候補に分解し、RICE で採点した。
全 20 候補を本ラウンドで実装する（ユーザー選択: 全 20 件）。

## RICE 採点（同一基準）

Reach は 1〜10 の相対指標（今後 1 年の保守関与頻度）、Impact は 3 / 2 / 1 / 0.5 / 0.25、Confidence は推定の確信度、Effort は SP。
RICE スコア = (Reach × Impact × Confidence) / Effort。

| 順位 | 候補 | RICE | Reach | Impact | Confidence | Effort | 根拠・依存 |
|---:|---|---:|---:|---:|---:|---:|---|
| 1 | C18 ワーカーが待機前にページ画像を解放 | 3.20 | 4 | 1 | 0.8 | 1 | 予約解放後も `DynamicImage` が待機中に残る（pages.rs） |
| 2 | C1 `PreparedPage` の所有権入口（RGB コピー回避） | 2.67 | 5 | 2 | 0.8 | 3 | RGB8 入力でも最大 403 MB を複写（page.rs） |
| 3 | C4 pack 後に crop を解放 | 2.40 | 6 | 1 | 0.8 | 2 | 全 crop を最後まで保持（recognize/mod.rs） |
| 4 | C2 ページサイズ検証を構築境界に集約 | 2.00 | 5 | 1 | 0.8 | 2 | C1 の後。check_input_size が 3 回 |
| 5 | C9 tract/ort の入力生成・エラー文言を統一 | 2.00 | 4 | 1 | 1.0 | 2 | 平行文言と `{err}`/`{err:?}` のずれ |
| 6 | C16 letterbox 行キャッシュをタップ数に追従 | 1.60 | 4 | 1 | 0.8 | 2 | 4 行固定で大倍率縮小の再利用が効かない |
| 7 | C17 検出器 `x` / logits の早期解放と PSE 再利用 | 1.60 | 4 | 1 | 0.8 | 2 | 約 40 MB/ページを保持 |
| 8 | C6 `backend/tract.rs` を cache/load/run に分割 | 1.28 | 8 | 1 | 0.8 | 5 | 複数の変更理由が同居 |
| 9 | C7 `recognize/mod.rs` を分割 | 1.28 | 8 | 1 | 0.8 | 5 | C5 の後（同一ファイル） |
| 10 | C13 アセット上限・検証順・エラー分類を統一 | 1.28 | 4 | 2 | 0.8 | 5 | 層ごとに別定義 |
| 11 | C19 テスト fixture を共通化 | 1.25 | 5 | 0.5 | 1.0 | 2 | vocab / LCG / models_dir の重複 |
| 12 | C5 予算式を `MemoryModel` に集約 | 1.07 | 4 | 1 | 0.8 | 3 | C7 の前提 |
| 13 | C3 `LineGeometry` + `ValidatedLines` | 0.96 | 6 | 1 | 0.8 | 5 | 同一行ジオメトリの多重計算 |
| 14 | C11 `create_backend` を `BackendOptions` に | 0.80 | 4 | 0.5 | 0.8 | 2 | Option 3 連続の位置引数 |
| 15 | C14 `PageSource` の stop 分離・ロック外 `next()` | 0.80 | 3 | 1 | 0.8 | 3 | ユーザーコードをロック内で実行 |
| 16 | C20 `map_ordered` のスレッド生成削減 | 0.67 | 4 | 1 | 0.5 | 3 | 効果は未計測 |
| 17 | C12 redirect 検証を同一パーサに一本化 | 0.60 | 2 | 3 | 0.8 | 8 | セキュリティ境界（RICE 下位でも優先可） |
| 18 | C8 `lib.rs` の download/テストサポート整理 | 0.60 | 3 | 0.5 | 0.8 | 2 | 責務の同居 |
| 19 | C10 trait 階層を blanket adapter に統合 | 0.48 | 3 | 1 | 0.8 | 5 | C9 の後 |
| 20 | C15 キャッシュ GC・プロセス間ロック | 0.20 | 2 | 1 | 0.5 | 5 | 効果が不確か |

### 順序の逸脱

- C7（9 位）は C5（12 位）と同じ `recognize/mod.rs` を触り、分割の前提として予算コードの集約が必要なため、実装は C5 → C7 の順で行う。
- C19（テスト fixture）は全テストファイルに触れるため最後に回す。

## 実行バッチ（ファイル排他・依存順）

1. **Batch A（小粒・別ファイル）**: C18（pages.rs）、C16（detect/letterbox.rs）、C17（detect/mod.rs, pse.rs）、C20（parallel.rs）
2. **Batch B（backend 契約）**: C9 → C11 → C10（backend/mod.rs, tract.rs, ort.rs）
3. **Batch C（backend 分割）**: C6（backend/tract.rs → tract/）
4. **Batch D（ページ準備）**: C1 → C2（page.rs, lib.rs, detect/*, recognize/*）
5. **Batch E（認識）**: C4 → C5 → C7 → C3（recognize/mod.rs）
6. **Batch F（download/cache）**: C13 → C15 → C12（download.rs, loader.rs, manifest.rs, lib.rs）
7. **Batch G（pages）**: C14（pages.rs、C18 の後）
8. **Batch H（lib 整理・fixture）**: C8（lib.rs）→ C19（テスト全体）

## 台帳送り・次ラウンド予約

なし（20 候補すべて本ラウンド対象）。

## 結果（2026-12-23）

全 20 候補を実装・検証し、16 の PBI としてアーカイブした（複数候補を同一変更にまとめたものがある）。

| 候補 | PBI | 内容 |
|---|---|---|
| C18 | 113 | ワーカーが待機前にページ画像を解放 |
| C16 | 114 | letterbox 行キャッシュをタップ数に追従 |
| C17 | 115 | 検出器バッファの早期解放と PSE 確率配列の廃止 |
| C20 | 116 | map_ordered のスレッド生成を 1 スコープに |
| C9 | 117 | tract/ort の入力形状・エラー文言を統一 |
| C11 | 118 | create_backend を BackendOptions に |
| C10 | 119 | 排他バックエンドのアダプタを generics に |
| C6 | 120 | backend/tract.rs を cache / load / rewrite / tests に分割 |
| C1 + C2 | 121 | ページ RGB の借用化と寸法検証の単一境界化 |
| C4 + C5 | 122 | crop の早期解放と MemoryModel 集約 |
| C3 | 123 | 行ジオメトリの単一計算 |
| C7 | 124 | recognize/mod.rs を budget / plan / tests に分割 |
| C12 + C13 + C15 | 127 | URL 検証・資産上限/分類・キャッシュ管理 |
| C14 | 128 | PageSource の停止フラグ分離 |
| C8 | 129 | download 回復判定を download.rs へ |
| C19 | 130 | テスト fixture の共通化 |

### 次ラウンド予約（積み残し）

- `plan_batches` の参照実装コピー（`src/recognize/tests.rs`）の property test 化
- `PageBudget` の待機上限・キャンセル・release 時の会計検証
- `decode_batch_output` の crop 欠落時 `unwrap_or(0)`
- PSE の `seeded` ビットセット化（展開意味論を変えずに 1 MB 削減）

