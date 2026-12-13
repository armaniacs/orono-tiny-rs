# PBI: バケット化の実モデル等価性テスト（バケット有無の行単位比較）

## レビュー指摘

- `R-01`（code review 2026-12-13 / Critical #1）: バケット化は**全行**の入力形状を変える。等価性の根拠は「手動 eval で合成10頁 CER 0.00pt」のみで、リポジトリ内のテストは fake backend しか使わない。
- `R-13`（Suggestion #10）: 頁 CER は集計値であり、行単位の文字列一致の記録がない（compensating error を排除できない）。
- 現状 `tests/e2e_real_models.rs:239` は平均 CER 10% 以下を判定するため、1〜2文字の退行を検出できない。`tests/` に bucket 関連テストは無い（`grep -rn "bucket" tests/` が空）。

## ユーザーストーリー

ライブラリメンテナとして、バケット化が実モデルで文字を変えていないことを自動で検証したい、なぜなら現在の根拠は gitignore された fixture に対する一度きりの手動計測で、将来の変更で退行しても気づけないから

## ビジネス価値

- 「バケット化は出力を変えない」という公開 CHANGELOG の主張を、再現可能なテストで裏付ける
- バケット幅（`FRAME_BUCKET_SIZE`）やパディング方針を将来変更したときの回帰検出網になる
- 測定方法: 同一頁をバケットあり／正確フレーム長で認識し、行単位でテキスト完全一致・confidence 差 ≤ 5e-2 を確認

## BDD受け入れシナリオ

```gherkin
Scenario: 同一頁でバケット有無の出力が行単位一致する
  Given 実モデルを配置し、縦横混在・行長混在の合成頁がある
  When  バケットありと正確フレーム長（Exact）でそれぞれ認識する
  Then  行数・行順・各テキストが完全一致し、confidence の差が 5e-2 以内である（総崩れ検出用）

Scenario: バケット境界を跨ぐ行長でも一致する
  Given 25・26・27・32 フレームに整流される行を含む頁がある
  When  両モードで認識する
  Then  各行のテキストが一致し、バケット側にのみ余分な文字が現れない

Scenario: モデル未配置の環境では通常テストに影響しない
  Given ORONO_MODELS_DIR が存在しない
  When  cargo test を実行する
  Then  等価性テストは ignore されてスキップされ、他のテストは全パスする
```

## 受け入れ基準

- [x] 内部にテスト専用のグルーピング切替（`Grouping::Bucket` / `Grouping::Exact`）を追加し、公開 API・`OronoConfig` は変更しない
- [x] `#[ignore]` 付きの実モデル等価テストを追加し、実行手順（環境変数・fixture 生成）をコメントと docs に記載する
- [x] 行単位一致を表明する（テキスト完全一致が主判定。confidence は実測最大 3.84e-2 のため `5e-2` を総崩れ検出用の上限とした。`1e-5` が得られない根拠は eval §7 に記録）
- [x] `docs/eval/2026-12-12-ppocrv6-comparison.md` §7 に「頁 CER 一致」に加えて「行単位一致（行数・対象頁）」を追記する
- [x] 通常の `cargo test` が全パスする（109 passed / 7 ignored。既存テストに単体・統合テストを追加、実モデル 1 件は ignore）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` が警告ゼロで通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト

- 実モデル＋合成 `mixed` 頁でのバケット有無比較（`#[ignore]`、`ORONO_MODELS_DIR` と `ORONO_E2E_PAGE` の既存規約を踏襲）
- 実装前に「Exact モードで現行と同一の出力になる」ことを確認し、テストの土台が正しいことを先に固定する

### 統合テスト

- `src/recognize/mod.rs` の `#[cfg(test)]` から `recognize_lines_with(..., Grouping::Exact)` を呼び、fake backend でもシームが動くことを確認

### 単体テスト

- `Grouping` の選択でグループキーだけが変わり、パディング幅計算が変わらないことのテスト（`Exact` では全行 `frames = crop.frames`）

## 実装アプローチ

- **Outside-In**: まず `Grouping::Exact` で「現行の単一行推論と同じ結果」になるテストを Green にし、次に実モデル比較を Red で追加
- **Red-Green-Refactor**: シーム追加 → 実モデルテスト → 差が出た場合は原因を切り分けて（受容野か CTC 打ち切りか）記録
- **リファクタリング**: `recognize_lines` は薄いラッパにし、本体は `recognize_lines_with` に集約

## 見積もり

5 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項

- 依存関係: なし（PBI-17 は PR #21 として DONE）
- テスタビリティ: 実モデルは `ModelBundle::from_dir` ＋ `TractBackend::from_bundle` が `pub(crate)` のため、テストは `src/` 配下の `#[cfg(test)]` に置くか、既存 `tests/` と同じ環境変数規約で統合テスト化する
- 非機能要件: 実モデル推論を含むため実行時間が長い。`#[ignore]` を必須とし、通常 CI に載せない
- 注意: モデルバイナリ・実スキャン画像をコミットしない（`AGENTS.md` の絶対制約）

## 実装者向け注記

### 現状コードの確認（着手前に必ず実行すること）

```bash
# バケット化と prefix 打ち切りを確認
sed -n '15,60p' src/recognize/mod.rs
sed -n '160,180p' src/recognize/mod.rs
# 実モデルテストの環境変数規約と判定閾値を確認
sed -n '123,145p' tests/e2e_real_models.rs
sed -n '207,245p' tests/e2e_real_models.rs
# バケット関連テストが無いことを確認
grep -rn "bucket" tests/ src/recognize/mod.rs | head
```

確認済み（2026-12-13）: バケット幅は `FRAME_BUCKET_SIZE = 8`（`src/recognize/mod.rs:19`）、デコードは `steps.min(original_frames)`（`:177`）。`tests/` にバケット関連テストは無い。既存 e2e は平均 CER 10% 判定のみ。

### 実装手順

1. `recognize_lines` を `recognize_lines_with(..., Grouping)` のラッパにし、`Grouping::Exact` で全行 `crop.frames` をキーに使う分岐を追加する。fake backend で両モードの出力が一致することを確認（Equal のはず）。
2. 実モデルを読み込む `#[ignore]` テストを追加する。頁は既存の `ORONO_E2E_PAGE` または `scripts/generate_synthetic_eval.py` の `mixed` 頁を使う。
3. 両モードで `recognize_lines` を呼び、`Vec<TextLine>` を index 順に比較する（テキスト完全一致、confidence 差 ≤ 5e-2、orientation 一致）。
4. 結果を eval レポート §7 に「行単位一致」として追記する。

### 落とし穴

- 語彙はバンドルの `vocab.json`（8708 件）を使う。テスト用の合成語彙 `<1>` を使うと実モデル出力と比較できない。
- モデル出力の絶対値は環境（CPU 実装差）で揺れ得るため、**2モード間の一致**のみを表明し、外部の正解文字列とは比較しない。
- `Exact` モードでも RectifiedLine の最終フレームは 16px 境界まで白パディング済みである点は共通。差が出るのはバケット追加分のフレームに限られる。
- confidence の比較は `f32` 完全一致ではなく 5e-2 以内とする（入力幅が変わると `tract` の形状別カーネル選択と境界文脈が変わり、実測最大 3.84e-2 の差が出るため。根拠は eval §7）。
- 実装コストを避けるために `cfg!(test)` で分岐させない（同一バイナリで両モードを呼べなくなる）。

## 実装結果（2026-12-13）

- コミット: `97612c2 test(recognize): add real-model bucket/exact grouping parity coverage`
- `Grouping::Bucket` / `Grouping::Exact` を内部シームとして追加。公開 API・`OronoConfig` は変更なし。
- fake backend の単体テストで、グルーピングが変えるのはフレームキーとパディング幅だけであることを固定。
- 実モデル `#[ignore]` テストを追加。合成 10 頁・計 92 行でテキスト不一致 0 行。confidence は入力幅により最大 `3.84e-2` 差が出るため、テキスト完全一致を主判定とし `5e-2` を総崩れ検出用の上限とした（eval §7）。
- テキストは行ごとの完全一致で比較しており、ハッシュ比較より強い判定である。confidence の `5e-2` は総崩れ検出用で、微妙な劣化は頁 CER（`eval_bench`）と組み合わせて確認する。
- 検証: `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test`（109 passed, 7 ignored）。

## Definition of Done

- [x] 全BDDシナリオが自動テストとして実装されパスする
- [x] 実モデルでの行単位一致が eval レポートに記録されている
- [x] テストカバレッジが基準を満たす（E2E/統合/単体すべて）
- [x] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が警告ゼロで通る
- [x] コードレビュー完了
- [x] リファクタリング完了（グリーン後）
- [x] ドキュメント更新済み（`pbi/README.md` ステータス更新、設計書の該当記述は PBI-28）
