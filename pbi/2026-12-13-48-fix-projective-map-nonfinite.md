# PBI: 射影変換の逆行列が非有限なら退化として扱う

## ユーザーストーリー
ライブラリ利用者として、極端に潰れた quad を渡したときに非有限の座標で無言に別の画素を読むのではなく、退化として明示的に扱ってほしい、なぜなら determinant が subnormal のとき `1.0 / determinant` が `inf` になり、NaN/inf が後段の warp に伝播するから。

## ビジネス価値
- 無言の誤読（別座標の画素を読む）を、行番号付きの明示的なエラーに変える。
- `is_degenerate` と `rectify_line` が同じ quad に対して同じ判定基準になる。

## BDD受け入れシナリオ

```gherkin
Scenario: 逆行列が非有限になる quad は None になる
  Given 極端に潰れた座標の quad
  When projective_map を呼ぶ
  Then None が返り、inf/NaN の行列を返さない

Scenario: 退化 quad は行番号付きで報告される
  Given 上記 quad を2行目に含む行リスト
  When recognize_detected を呼ぶ
  Then OronoError::Inference のメッセージに "line 1" と向きが含まれる

Scenario: 通常の台形 quad は従来どおり変換できる
  Given [[0,0],[9,0],[9,4],[0,4]] と 10x5 の crop
  When projective_map を呼ぶ
  Then 単位行列相当の有限な値が返る
```

## 受け入れ基準
- [x] `1.0 / determinant` が非有限なら `None`
- [x] 返す 9 成分が全て有限であることをテストで固定
- [x] 既存の `regular_quad_matches_projective_identity_mapping` が通る
- [x] `is_degenerate(q) == true` のとき `rectify_line(q).is_none()` であることが複数 quad で確認される

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- `recognize_detected` に極端な quad を渡し、行番号付きエラーになることを確認（fake backend, `fail: true`）。

### 統合テスト
- `is_degenerate` と `rectify_line` の判定が一致することを quad 群で確認。

### 単体テスト
- 逆行列計算を純関数に切り出し、subnormal determinant を直接与えて None になることを確認（座標から subnormal を作るのは不安定なため）。
- 極端な座標（1e-30〜1e30）の quad 群で、`Some` なら全成分が有限であることを確認。

## 実装アプローチ
- まず `projective_map` から逆行列部分を `invert_homography(...) -> Option<[f64; 9]>` のような純関数へ抜き出す（Refactor、既存テスト維持）。
- 非有限ケースのテスト（Red）→ `inverse_determinant.is_finite()` ガード（Green）。

## 見積もり
1 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: PBI-37（退化 quad の扱い）
- テスタビリティ: subnormal な determinant は座標入力から作るのが難しいため、純関数の切り出しが現実的。
- 非機能要件: 座標が非有限でも panic はしない（飽和キャスト）が、無言の誤読は防ぐ。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "inverse_determinant\|fn projective_map" src/recognize/rectify.rs
```

確認済み（2026-12-13）: `src/recognize/rectify.rs:125` が `let inverse_determinant = 1.0 / determinant;`。ガードは `determinant == 0.0 || !determinant.is_finite()` のみ。

### 実装手順
1. 逆行列部分を純関数に切り出す（既存テストを維持）。
2. subnormal determinant を与えるテストを書く（Red）。
3. `inverse_determinant.is_finite()` を足す（Green）。
4. 極端座標のプロパティ風テストを足す。

### 落とし穴
- `is_degenerate` は `projective_map(...).is_none()` に依存する。ガード追加で「退化」と判定される quad が増えるため、エラーメッセージのテストも更新する。
- `determinant == 0.0` の比較は `-0.0` も真になるのでそのまま使える。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み
