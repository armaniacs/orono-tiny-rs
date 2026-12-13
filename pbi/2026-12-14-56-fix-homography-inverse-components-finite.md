# PBI: invert_homography が返す全成分の有限性を保証する

## ユーザーストーリー
ライブラリ利用者として、退化した quad から inf/NaN の座標が後段へ渡らないでほしい、なぜなら現在は `1 / determinant` の有限性しか確認しておらず、`cofactor * 1/det` が overflow して inf になる可能性をコードが排除できていないから。

## ビジネス価値
- 「返す行列は常に有限」という不変条件がコードで保証され、テストでも固定される。
- 無言の誤座標読み取りを防ぐ防御が一段強くなる。

## BDD受け入れシナリオ

```gherkin
Scenario: Some を返すなら全成分が有限
  Given 極端な係数・quad の組
  When invert_homography / projective_map を呼ぶ
  Then Some の場合、返す9成分はすべて有限である

Scenario: subnormal determinant は従来どおり None
  Given determinant が 1e-320 になる係数
  When invert_homography を呼ぶ
  Then None が返る
```

## 受け入れ基準
- [x] 返す前に 9 成分全ての有限性を確認している
- [x] 「Some なら全成分有限」を極端値のテストで固定している
- [x] subnormal determinant の既存テストと identity テストが通る
- [x] 具体的な失敗入力を構成できた（`[1e-308, 1.0, 0.0, 1.0 - 1e-16, 1e308, 0.0, 0.0, 0.0]` → 旧コードで `Some([inf, ...])`）ため、Red を確認してから修正した

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 該当なし（純関数）。

### 統合テスト
- `degenerate_quads_are_never_rectified` が引き続き通ること。

### 単体テスト
- 極端な係数（1e-308〜1e308）の組み合わせで `Some` なら全成分有限。
- 極端な quad（1e-30〜f32::MAX）で `Some` なら全成分有限（既存 `projective_map_output_is_always_finite` を拡張）。
- subnormal determinant は `None`。

## 実装アプローチ
- **Red**: まず「積が overflow する係数」を探索するテストを書く。見つかれば Red。
- **Green**: 9 成分の有限性チェックを追加。
- **Refactor**: doc を「inverse is not finite」から「inverse entries are not finite」へ。

## 見積もり
1 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-48
- テスタビリティ: `invert_homography` は純関数で係数を直接与えられる。
- 非機能要件: 追加チェックは 9 回の `is_finite` のみ。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '125,145p' src/recognize/rectify.rs
```

確認済み（2026-12-14）: `src/recognize/rectify.rs:139` は `Some(cofactors.map(|v| v * inverse_determinant))` を返す。ガードは determinant と `inverse_determinant` の有限性のみ。

### 実装手順
1. 極端な係数を総当たりするテストを追加し、inf 成分が出る入力を探索する。
2. 見つかれば Red を確認してから、以下の形で Green にする。

```rust
let inverse = cofactors.map(|v| v * inverse_determinant);
inverse.iter().all(|v| v.is_finite()).then_some(inverse)
```

3. 見つからなければ、テストが事前に通ることを記録した上で不変条件チェックを追加する。

### 落とし穴
- 失敗入力を無理に作ってテストの前提を捏造しない（AGENTS.md の事実と推測を混ぜない）。
- determinant が `-0.0` の場合も既存の `== 0.0` で弾ける。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
