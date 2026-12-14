# PBI: ページ単位の大きなバッファコピーを減らす

## ユーザーストーリー
ライブラリ利用者として、行の多いページでもピークメモリを抑えたい。いまは 1 回の `recognize()` でページ全体の RGB コピーを 2 回作り、検出器・認識器のテンソルとして入出力も重ねてコピーしているからだ。

## ビジネス価値
- ピーク RSS とコピーにかかる時間を減らす。
- 出力はビット単位で変えない。

## BDD受け入れシナリオ

```gherkin
Scenario: RGB8 入力はページ全体をコピーしない
  Given RGB8 の DynamicImage
  When recognize する
  Then 前処理は入力バッファを借用し、to_rgb8 のコピーを作らない

Scenario: 出力は変わらない
  Given synthetic と long_lines のページ
  When 変更前後で recognize する
  Then 認識テキスト・行数・座標が全ページ一致する
```

## 受け入れ基準
- [ ] 検出と認識の RGB 変換を、RGB8 なら借用、Luma8 なら gray を直接使う形にする（グレースケール変換式は Luma 入力に対して恒等であることをテストで固定する）
- [ ] 検出器の入力テンソルを、コピーではなく所有権の移動で作る。出力も同様に移動で受ける
- [ ] 認識器の出力 logits のコピーを避ける
- [ ] letterbox と rectify の golden テスト、ADR 0003 の不変性テストが通る
- [ ] interleaved A/B で速度・ピーク RSS・出力一致を記録する（127 行ページを含む）

## テスト戦略（t_wadaスタイル）

### 統合
- RGB8 / Luma8 / RGBA8 の入力で、変更前の `to_rgb8` 経路と検出・認識結果が一致する。

### 単体
- `to_gray` が (v, v, v) に対して v を返す（全 256 値）。

## 実装アプローチ
- **Red**: 入力形式ごとの一致テストと、グレースケール恒等性のテスト。
- **Green**: `Cow` で借用 / 変換を切り替える内部ヘルパーを入れる。テンソルは `tract_ndarray::Array` から `Tensor::from` で作る。
- **Refactor**: 二重に計上していた in-flight 予算の見積もりを、コピー削減後の実態に合わせるかを実測で判断する。

## 見積もり
5 ストーリーポイント

## 技術的考慮事項
- 依存関係: 63
- 公開 API（`recognize` / `detect` / `recognize_detected` のシグネチャ）は変えない。
- 予算定数（`RECOGNIZER_INFLIGHT_BUDGET_BYTES` など）を変えると上限の挙動が変わるため、変える場合は根拠を ADR に残す。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "to_rgb8" src/detect/mod.rs src/recognize/mod.rs
grep -n "to_vec()" src/backend/tract.rs
```

確認済み（2026-12-15）: `detect/mod.rs:60` と `recognize/mod.rs:284` で `to_rgb8()`、`tract.rs:243,468` で出力の `.to_vec()`、`tract.rs:231,341` で `Tensor::from_shape` が入力をコピーしている。

### 落とし穴
- `Tensor::from_shape(&shape, &[T])` はスライスをコピーする。所有権を渡すには `Vec` を ndarray に変換してから `Tensor::from` を使う。

## Definition of Done
- [ ] A/B 結果を評価記録と CHANGELOG に反映し、CI が通り main にマージされる
