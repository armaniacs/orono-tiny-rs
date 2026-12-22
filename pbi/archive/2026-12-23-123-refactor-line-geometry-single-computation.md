# PBI: 行ジオメトリを 1 回だけ計算し検証と warp で共有する（refactor）

## ユーザーストーリー
保守担当者として、1 行の crop 寸法・ホモグラフィが検証・予算・warp の各層で再計算される状態をやめたい。幾何の規則が 3 層に散っていると、境界条件の修正がどこへ波及するか読めない。

## 優先度
- 順位: 13 / 20（RICE 0.96）
- 根拠: 1 行あたり最大 5 回の寸法計算・3 回のホモグラフィ計算を削る。`holistic-code-improvement` 2026-12-23 ラウンド C3。

## BDD受け入れシナリオ

```gherkin
Scenario: 検証と warp が同じジオメトリを使う
  Given 通常の quad と orientation
  When 行を検証して crop する
  Then 寸法・フレーム数・ホモグラフィは 1 回の CropGeometry 計算から取られる

Scenario: 退化の判定は従来と一致する
  Given 非有限座標・特異ホモグラフィ・長すぎる quad
  When 検証する
  Then 非有限と特異だけが退化エラーになり、長すぎる quad は予算側で扱われる
```

## 受け入れ基準
- [x] `rectify::CropGeometry`（dims / frames / vertical / homography）と `crop_geometry` を追加する
- [x] `validate_lines` はジオメトリを 1 回計算し、`is_singular` と frames を再利用する
- [x] `rectify_line_with_geometry` を使い、認識ループでホモグラフィを再計算しない
- [x] 退化・予算・エラー文言の挙動は従来と一致する
- [x] 既存の rectify / recognize テストが通る

## テスト戦略
- 回帰: rectify の数値・境界テストと recognize の等価性テスト。
- 単体: `CropGeometry` の退化判定。

## 見積もり
5 ストーリーポイント。

## Definition of Done
- [x] 全 BDD シナリオが既存テストとの等価性で確認される
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が通る
- [x] 公開 API・挙動は不変
- [x] CHANGELOG 更新
