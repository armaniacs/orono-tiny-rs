# PBI: 検出器の一時バッファを早期解放し PSE の作業領域を減らす（fix）

## ユーザーストーリー
メモリ制約のある環境で動かす運用者として、検出中に不要になった大きな一時バッファが後段の間も残らないでほしい。`x`（約 12.6 MB）は推論後、`text_logits`（約 8.4 MB）は PSE 後にしか使わないのに、関数末尾まで保持されている。

## 優先度
- 順位: 7 / 20（RICE 1.60）
- 根拠: ページあたり約 40 MB の一時メモリを削れる。`holistic-code-improvement` 2026-12-23 ラウンド C17。

## BDD受け入れシナリオ

```gherkin
Scenario: 推論後の入力テンソルは保持されない
  Given 通常の RGB ページ
  When 検出を実行する
  Then 検出結果は従来と同一で、PSE 実行時に入力 x は生存していない

Scenario: PSE の作業領域が削減される
  Given 1024x1024 の検出マップ
  When PSE を実行する
  Then ラベル付け結果は従来と同一で、全画素分の確率配列を追加確保しない
```

## 受け入れ基準
- [x] `detect_lines_on_page` で `DetectorInputs` を分解し、推論直後に `x` を drop する
- [x] `text_logits` と valid マスクも PSE 後に drop する（スコープ分離）
- [x] `probabilities` 配列を廃止し、シグモイドを領域集計時に必要分だけ計算する（同一の式・同一の加算順でビット等価）
- [x] 既存の PSE テスト・検出テストがすべて通る（出力ビット一致）
- [x] 公開 API・エラー文言は変更しない

## 補足
- `seeded` の `labels` 統合や `queue` の共有は、展開時に未採用コアを吸収する既存意味論と衝突するため見送り（次ラウンドでビットセット化を再検討）。

## テスト戦略
- 単体（pse）: 既存の領域分割・スコア・FIFO テストが等価性を固定する。
- 回帰（detect）: 既存の検出テスト一式。

## 見積もり
2 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオが既存テストとの等価性で確認される
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API・挙動は不変
- [x] CHANGELOG 更新
