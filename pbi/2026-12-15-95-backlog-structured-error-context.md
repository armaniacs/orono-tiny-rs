# PBI: 公開エラー型で失敗種別と行文脈を構造化する（backlog）

## ユーザーストーリー
`pdfukei` など本クレートを統合する開発者として、`OronoError` から入力不正・バックエンド推論失敗・worker panic・I/O 失敗を型で判別し、リトライ可否や利用者向けメッセージを安定して決めたい。現在 `OronoError::Inference(String)` に複数種別が文字列で混在し、行文脈もエラー文字列の再マッチで後付けされているため、クラシフィケーションが文言変更に脆く、コンパイラの網羅性チェックも効かないからだ。

## ビジネス価値
- 統合側がエラー種別に応じて再試行・スキップ・表示切替を安全に実装できる。
- 行番号・向き・quad などの文脈を文字列から解析せずに取得でき、診断ログと UI 表示の両方で活用できる。
- エラー分類の変更が型で追えるようになり、文言変更による互換性事故を減らせる。

## 優先度
- 順位: 9 / 10
- RICEスコア: 0.16（Reach=2 / Impact=1 / Confidence=40% / Effort=5 SP）
- 根拠: 現時点で具体的な利用側の分類要件は確認されておらず、公開 API と既存テストの期待値に触れる設計判断が必要。着手条件を満たすまで待つ backlog。

## BDD受け入れシナリオ

```gherkin
Scenario: 退化した行の失敗を行番号と向きと quad つきで取得できる
  Given 退化した quad を持つ行を含む入力がある
  When recognize_detected が失敗する
  Then 呼び出し側は文字列を解析せずに行の位置・向き・quad・理由を取得できる

Scenario: worker panic は推論失敗と区別できる
  Given ワーカーが panic するバックエンドがある
  When ページ処理または認識が失敗する
  Then 返るエラーは worker panic であることが型で分かり、元の panic メッセージも保持される

Scenario: 既存の表示文言とエラー処理は壊れない
  Given 従来の各エラー条件がある
  When 各エラーを Display する
  Then 操作・パス・行文脈を含む人間向けメッセージが従来どおり読める
```

## 受け入れ基準
- [ ] 失敗分類（入力検証違反 / バックエンド初期化 / 推論実行 / worker panic / I/O / 予算超過 など）と境界の文脈を、公開エラーから文字列解析なしで取得できる
- [ ] `src/recognize/mod.rs:448-456` の文字列再マッチによる行文脈付与を、型付きの文脈保持へ置き換える
- [ ] `src/recognize/mod.rs:274-277`（退化 quad）、`src/pages.rs:214-218`（イテレータ panic）、`src/detect/letterbox.rs:235-238`（RGB バッファ長違反）、`src/recognize/mod.rs:394-398`（バックエンド結果件数違反）の失敗分類を整理し、同じ種別を場当たり的に `Inference` へ入れない
- [ ] 既存の Display 文言とテストが期待するメッセージ互換性を確認する。破壊的になる場合は 0.2 系では非破壊な追加（`#[non_exhaustive]` のvariant追加・フィールド追加）に収めるか、0.3.0 の破壊的変更として分離する
- [ ] 監査対象の利用側（`examples/pdfukei_adapter.rs` など）が影響を受ける場合、移行例を `docs/pdfukei-integration.md` に追記する
- [ ] CHANGELOG と rustdoc の移行ガイドを更新する

## テスト戦略（t_wadaスタイル）

### 単体テスト
- 各失敗条件（退化 quad、NaN quad、非有限 logits、worker panic、バックエンド結果件数不一致、RGB バッファ長不一致、予算超過、I/O）について、得られるエラー種別・文脈フィールド・Display メッセージを表駆動で確認する。
- `Display` に操作・パス・行番号・向き・quad が含まれること、`Error::source` が保持されることを確認する。

### 統合テスト
- 既存の公開 API 契約テスト（`tests/public_api.rs`）と `cargo test --doc` の移行スニペットが通ることを確認する。
- `examples/pdfukei_adapter.rs` がビルド・テストできることを確認する。

## 実装アプローチ
- **Red**: 代表的な失敗条件で望むエラー形状・文脈取得をテストに書く（ただし公開 API の設計を先に決めるため、着手時に設計メモを別途作成する）。
- **Green**: 非破壊な範囲で variant / 構造化フィールドを追加し、内部の `map_err` を置き換える。
- **Refactor**: 文字列連結による文脈付与を除去し、`Display` 実装へ集約する。

## 見積もり
5 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。`PBI-94`（`from_pretrained` の分類）とは領域が近いが、`PBI-94` は現行 variant の判定だけで完結する。
- **再開条件**: `pdfukei` など利用側でエラー種別による再試行・スキップ・表示切替の要件が出たとき、または 0.3.0 の破壊的変更を検討するタイミング。どちらもない場合は着手しない。
- `OronoError` は `#[non_exhaustive]` だが、既存条件の variant を `Inference` から別 variant へ移すと、`matches!(err, OronoError::Inference(_))` に依存する利用側・テストの挙動が変わる。互換性方針を着手前に決める。
- `WorkerPanic` のような新 variant を足すだけでも、既存のワーカー panic テストが期待する文字列・variant を移行する必要がある。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "Inference(String)\|pub enum OronoError" -A45 src/error.rs
grep -n "OronoError::Inference" src/recognize/mod.rs src/pages.rs src/detect/letterbox.rs | head -40
```

確認済み（2026-12-15）: 以下は未実装。
- `src/error.rs:54-56` の `Inference(String)` が、退化 quad（`src/recognize/mod.rs:274-277`）、ページ処理 panic（`src/pages.rs:214-218`）、RGB バッファ長違反（`src/detect/letterbox.rs:235-238`）、認識器結果件数違反（`src/recognize/mod.rs:394-398`）、CTC 非有限 logit などに使われている。
- `src/recognize/mod.rs:448-456` は `ctc::greedy_decode` の `OronoError::Inference(msg)` を match して、行番号・向き・quad を文字列に前置している。
- 公開エラー型は `#[non_exhaustive]`（`src/error.rs:10-11`）で variant 追加自体は非破壊だが、既存条件の variant 付け替えは挙動変更になる。

### 実装手順
1. 利用側の分類要件（再試行対象、利用者向け表示、ログ）を確認し、必要なエラー分類と文脈フィールドの設計メモを作る。
2. 0.2 系で非破壊に追加できる範囲か、0.3.0 待ちかを判断し、CHANGELOG / 移行ガイドに方針を記録する。
3. 内部の境界（backends, recognize, pages, letterbox）で文脈付きエラーを生成し、公開境界で `OronoError` へ変換する。
4. `Display` と `std::error::Error::source` の契約をテストで固定し、既存の文言依存テストを更新する。

### 落とし穴
- `Inference` の文字列に依存する既存テスト・利用側がある。移行期間中は `Display` の互換性を保つか、major/minor 方針を明確にする。
- 文脈を増やしても `std::error::Error::source` の連鎖（特に `Io`）を壊さない。
- panic の payload は文字列とは限らない（`non-string panic payload`）。構造化しても既存の `panic_message` のフォールバックを維持する。
- 入力検証エラーとバックエンド実行エラーを混同したまま variant を増やすと分類が増えるだけになる。利用側が実際に分岐する粒度に絞る。

## Definition of Done
- [ ] 再開条件を満たし、エラー分類・文脈の設計が承認されている
- [ ] 全 BDD シナリオが自動テストとしてパスする
- [ ] 公開 API の互換性方針と移行ガイドが文書化されている
- [ ] コードレビュー完了
- [ ] 必須チェックと `cargo test --doc` が通る
