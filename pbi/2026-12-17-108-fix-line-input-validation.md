# PBI: `recognize_detected` の行入力検証を強化し、未検査演算と過大 polygon を防ぐ

## ユーザーストーリー
`recognize_detected` に検出結果を渡す統合開発者として、信頼できない・極端に行数や polygon 点数が多い入力でも panic や想定外の大量メモリ確保が起きないようにしてほしい。現在 `validate_lines` は quad の退化と crop 予算だけを検査し、`polygon` は無検査で複製され、`estimated_request_bytes` は未検査の乗算を行っているからだ。

## ビジネス価値
- 悪意ある・壊れた `DetectedLine` 入力によるメモリ消費とデバッグビルドでの乗算 overflow panic を防ぐ。
- 検出器が生成する通常の polygon は従来どおり受け入れ、出力・公開 API を変更しない。
- 予算検証の一貫性を高め、エラーを文字列ではなく既存の `BudgetExceeded` / `Inference` で早期に返す。

## 優先度
- 順位: 9 / 12
- RICEスコア: 1.20（Reach=3 / Impact=1 / Confidence=0.8 / Effort=2 SP）
- 根拠: 公開 API 経由で到達可能な堅牢性の穴。既存の予算・検証関数に検査を足す形で閉じられ、通常入力の出力不変をテストできる。

## BDD受け入れシナリオ

```gherkin
Scenario: 極端に大きい polygon を持つ行は複製前に拒否される
  Given 1 行に数百万点の polygon を持つ DetectedLine がある
  When recognize_detected を実行する
  Then polygon の複製や長さ制限超過の確保を行う前に BudgetExceeded または検証エラーが返る

Scenario: 行数と polygon の合計が予算内なら従来どおり認識される
  Given 通常の検出結果と同じ程度の polygon を持つ行群がある
  When recognize_detected を実行する
  Then テキスト・信頼度・polygon は従来どおり返る

Scenario: 巨大な設定値や行数でもバッチ計画のメモリ見積もりが panic しない
  Given バッチサイズやフレーム数が極端な計画入力がある
  When estimated_request_bytes 相当の見積もりを計算する
  Then overflow せず安全な上限値に飽和し、debug/release どちらでも panic しない
```

## 受け入れ基準
- [ ] `validate_lines`（`src/recognize/mod.rs:371-394`）で `line.polygon.len()` の上限または合計バイト数を検査し、超過時は複製前に既存のエラー種別（`BudgetExceeded` など）で拒否する
- [ ] polygon 上限値は検出器の実出力（キャンバス 1024×1024 の近似輪郭）を十分包含する定数として文書化し、必要なら保持予算に `[f32; 2]` のサイズを計上する
- [ ] `ruby::retain_non_ruby` や出力 `TextLine` 構築で polygon を複製する前に上記検証が走ることを保証する（必要なら検証とフィルタの順序をテストで固定）
- [ ] `estimated_request_bytes` の乗算を `checked_mul` / `saturating_mul` 等に変更し、overflow 時は安全な飽和値（例: `usize::MAX`、結果として inflight が最小値に clamp される）を返す
- [ ] `request_retained_bytes` / `crop_bytes` / `max_items_within_budget` の既存の checked 演算と予算判定の契約を維持する
- [ ] 通常サイズの入力に対するバッチ構成・出力・エラー文言は変更しない
- [ ] 公開 API の型・シグネチャは変更しない

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- モック backend を使った `recognize_detected` の既存テストで、通常入力の結果が不変であることを確認する。
- 巨大 polygon を渡したときに backend が呼ばれずエラーになることを `recognize_detected` 公開 API（テスト用エンジン）経由で確認する。

### 統合テスト
- `recognize_lines_with` / `recognize_lines_on_rgb_with_options` 経由で、退化 quad と巨大 polygon のどちらが先に検証されるかを表駆動で確認する。
- 既存の `BudgetExceeded` テストと予算境界テストが通ることを確認する。

### 単体テスト
- `validate_lines` の polygon 長境界（上限ちょうど / 上限 +1、合計予算超過）テストを追加する。
- `estimated_request_bytes` を純関数として直接テストし、通常値と overflow 近傍値で panic しないこと・飽和値を確認する（可能なら 32-bit 相当の引数でも成立するよう checked 演算の戻り値でテストする）。
- 検出器が生成する最大級の polygon 長が上限内であることを `detect` モックテストまたは定数テストで確認する。

## 実装アプローチ
- **Red**: 巨大 polygon 拒否テストと `estimated_request_bytes` の overflow テスト（checked 化前は debug で panic するか、期待値を満たさない）を追加する。
- **Green**: `validate_lines` に polygon 検証を追加し、`estimated_request_bytes` を checked/saturating 化する。必要ならフィルタ前の検証順序を調整する。
- **Refactor**: 予算計算関数のコメントを更新し、通常入力の費用対効果を明記する。

## 見積もり
2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。PBI-106（plan_batches の線形化）と同じファイルを触るため順次実行を推奨。
- `DetectedLine.polygon` は公開フィールドであり、呼び出し側が任意の長さを渡せる。検出器自身の出力は 1024×1024 キャンバスの輪郭近似なので、上限を極端に小さくすると正規の入力契約を破る。目安として数千点以上を許容するか、保持予算ベース（バイト数課金）で判定し、テストで検出器出力が通ることを保証する。
- 「必ず `BudgetExceeded`」と「検証エラー」のどちらを返すかは既存の予算超過との整合で選び、PBI 実装時に rustdoc とテストで固定する。
- `estimated_request_bytes` は 64-bit では現実的入力で溢れないが、32-bit ターゲットや極端な引数で debug overflow を起こさないことを目的とする。飽和値の選択が `inflight_window` の `clamp(1, parallelism)` と整合することを確認する。
- 既存の `map_ordered` やルビ除外の計算量はこの PBI では扱わない。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '45,120p' src/recognize/mod.rs
sed -n '365,395p' src/recognize/mod.rs
sed -n '120,155p' src/ruby.rs
sed -n '635,655p' src/recognize/mod.rs
```

確認済み（2026-12-17）: 未実装。
- `src/recognize/mod.rs:51-65` の `crop_bytes` / `request_retained_bytes` は checked 演算を使用。
- `src/recognize/mod.rs:105-110` の `estimated_request_bytes` は `let pixels_per_item = frames * ...; let input = batch * ...; let logits = batch * frames * ...; (input + logits) * TRACT_WORKING_SET_MULTIPLIER` と未検査乗算・加算。
- `src/recognize/mod.rs:371-394` の `validate_lines` は `is_degenerate` と crop 予算（`crop_frames` のみ）を検査し、`line.polygon` を参照しない。
- `src/ruby.rs:145-152` の `retain_non_ruby` は `line.clone()` で polygon ごと複製する。
- `src/recognize/mod.rs:640-651` の最終出力構築は `line.polygon.clone()` を行う。

### 実装手順
1. 巨大 polygon の拒否テスト、通常 polygon の成功テスト、`estimated_request_bytes` の境界テストを追加する。
2. polygon の保持バイト数計算ヘルパ（checked）を追加し、`validate_lines` の crop 予算検査と合わせて複製前に判定する。エラー種別を既存のどちらに寄せるか決め、メッセージに合計と上限を含める。
3. `estimated_request_bytes` を checked 演算に変え、overflow 時は `usize::MAX` へ飽和させる（または明示的なエラー条件があるならそちらへ寄せる）。呼び出し側の `inflight_window` の挙動をテストする。
4. 通常入出力のパリティテストと全必須チェックを実行する。

### 落とし穴
- `validate_lines` は現在 `width == 0 || height == 0` のとき早期 `Ok(())` を返す。0 寸法の挙動（`recognize_detected` は空結果を返す契約）と整合させる。
- ルビ除外は `validate_lines` の後に実行される。polygon 検証をルビ除外より後ろに置くと、除外される行の巨大 polygon を複製してしまうので、検証は複製・フィルタより前に置く。
- `recognize_detected` のエラー順序（空行 → 語彙 → サイズ → 行検証）を変えない。既存テストで固定されている。
- 予算式 `request_retained_bytes` の `logits × 2` は PBI-103 の対象。この PBI では変えない。
- polygon 上限を公開定数にしない場合、根拠をコメントに残す。将来 `DetectedLine` に別のベクタフィールドが増えたら同じ検証が必要になる旨も記す。

## Definition of Done
- [ ] 全 BDD シナリオが自動テストとして実装されパスする
- [ ] polygon 検証と checked なメモリ見積もりのテストがある
- [ ] 通常入出力の回帰テストと必須チェックが通る
- [ ] コードレビュー完了
- [ ] ドキュメント（rustdoc / コメント / CHANGELOG 必要時）更新済み
