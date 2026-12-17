# PBI: レビュー残務の内部構造整理（到達不能 cfg 分岐・単一情報源・事前構築テスト）（backlog）

## ユーザーストーリー
保守担当者として、2026-12-16 のレビューで未修正のまま残った Low 指摘（`create_backend` の到達不能な feature 分岐、`RuntimeCapabilities` と `cfg` の二重管理、部分充填キャッシュの事前構築経路が `#[ignore]` テストでしか固定されていない点）を整理してほしい。ランタイム追加や tract 更新時に手動同期や見落としが起きる余地を残したくないからだ。

## ビジネス価値
- ランタイム機能追加・変更時の同期箇所を減らし、エラー文言のドリフトを防ぐ。
- PBI-99 で修正した plan 事前構築の部分充填経路を、モデル不要の通常テストで固定する。
- 公開 API・出力・挙動は変更しない。

## 優先度
- 順位: 12 / 12
- RICEスコア: 0.35（Reach=2 / Impact=0.5 / Confidence=0.7 / Effort=2 SP）
- 根拠: 現状の 2 ランタイムと既存テストで実害は小さい。**再開条件**: ランタイム追加・feature 構成変更・tract 更新時、または次の構造整理ラウンド。

## BDD受け入れシナリオ

```gherkin
Scenario: 未コンパイル feature の runtime 指定が一貫したエラーになる
  Given tract も ort も無効なビルド、または指定したランタイムの feature が無効なビルドがある
  When その runtime を指定してバックエンドを構築する
  Then 到達不能な重複分岐に依存せず、単一の判定で UnsupportedRuntime が返る

Scenario: plan 事前構築の残り容量切り詰めがモデルなしで検証される
  Given plan cache が一部埋まっている
  When 未キャッシュ shape の事前構築対象を決める
  Then 残り容量だけが選ばれ、モデル不要の単体テストで固定されている

Scenario: 既存のランタイム挙動とエラー文言は変わらない
  Given 各 feature 組み合わせのビルドがある
  When 設定検証とバックエンド生成を実行する
  Then 既存の対応可否とエラーメッセージは従来どおりである
```

## 受け入れ基準
- [ ] `src/backend/mod.rs:279-320` の `create_backend` で、入口の `capabilities().compiled` チェックと重複する `#[cfg(not(feature = ...))]` アームの扱いを整理し、feature 組み合わせの型整合を保ちながら到達不能な重複を解消または意図をコメントで明示する
- [ ] `RuntimeCapabilities::capabilities()` と `#[cfg]` の feature 判定のどちらを唯一の源にするかを決め、エラー文言のランタイム名を `RuntimeKind` から導出する等で手動同期を減らす
- [ ] `src/backend/tract.rs` の `prebuild_missing_plans` から、missing 収集・残り容量切り詰め・2 件しきい値判定をモデル不要の純関数へ切り出し、通常の単体テストで部分充填キャッシュ経路を固定する
- [ ] 4 feature 組み合わせ（default、`--no-default-features`、`--features ort`、`--no-default-features --features ort`、`--features download` を含む既存チェック）で `cargo check` / `cargo clippy` が通る
- [ ] 公開 API・出力・既存エラー文言（移行を意図しない限り）は変更しない

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 既存の公開 API テストと `cargo test --doc` が通ることを確認する。

### 統合テスト
- 各 feature 組み合わせで `cargo check` / `cargo clippy --all-targets -- -D warnings` を実行し、`create_backend` と設定検証の挙動が維持されることを確認する。

### 単体テスト
- 切り出した事前構築計画の純関数について、空キャッシュ・一部充填・満杯・容量 0・重複キー・失敗 shape 混在の表駆動テストを追加する。
- `RuntimeCapabilities` の一致テスト（`src/types.rs`）を維持・拡張する。

## 実装アプローチ
- **Red**: 切り出し対象の振る舞いを表す純関数テストを先に書く。
- **Green**: 事前構築選択の純関数を実装して `prebuild_missing_plans` から利用する。`create_backend` の cfg 分岐を整理する。
- **Refactor**: capability 判定のコメントとテストを同期し、ドキュメントを更新する。

## 見積もり
2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。PBI-99 の残務。
- `create_backend` の feature 無効アームは `match` の型整合のために必要になる場合がある。単純削除ではなく、cfg の書き方またはヘルパ関数で「入口判定が唯一の源」であることを構造化する。
- `prebuild_missing_plans` は `validate_recognizer_input` が失敗する request をスキップする既存挙動を持つ。純関数へ切り出す際にこのフィルタと重複キー除外、残り容量切り詰め、`missing.len() < 2` の早期リターン条件を落とさない。
- tract の実モデルテスト `#[ignore]` は維持しつつ、通常テストでロジックをカバーする二重化を避ける。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '279,325p' src/backend/mod.rs
sed -n '70,105p' src/types.rs
grep -n "prebuild_missing_plans\|prebuild_missing_plans_for_test" -A45 src/backend/tract.rs
```

確認済み（2026-12-17）: 未実装。元指摘は `plans/2026-12-16-1843-review-39a8241.md` の未修正 Low 3 件。
- `src/backend/mod.rs:286-288` で `runtime.capabilities().compiled` を検査した後、`:289-320` の `match` に `#[cfg(not(feature = "tract"))]` / `#[cfg(not(feature = "ort"))]` のアームが残っている。
- `src/types.rs:74-103` の `RuntimeCapabilities` が `cfg!(feature = ...)` を保持し、`create_backend` の `#[cfg]` と 2 系統ある。
- `src/backend/tract.rs:353-395` の `prebuild_missing_plans` は欠落収集・残り容量切り詰め・2 件しきい値判定を 1 関数で行い、部分充填経路の通常テストがない（`prebuild_missing_plans_for_test` はあるが `#[cfg(test)]` の実モデル寄りテストで使用）。

### 実装手順
1. 事前構築計画の純関数（例: `missing_plan_keys(requests, contains)` や `select_prebuild_keys`）のテストを追加する。
2. `prebuild_missing_plans` を純関数＋実際の構築・挿入へ分割する。
3. `create_backend` の cfg アームを整理し、全 feature 組み合わせで `cargo check` / `clippy` を実行する。
4. エラー文言のランタイム名導出が可能なら集約し、既存テストの文言期待を確認する。

### 落とし穴
- cfg の書き換えで特定 feature 組み合わせがコンパイル不能になりやすい。全組み合わせを必ずチェックする。
- エラー文言を変えると既存テストや利用側の文字列依存に影響するため、意図しない変更をしない。
- 純関数へ切り出す際に `batches` 内の重複キー（同じ shape の複数バッチ）の扱いを維持する。
- 実モデル `#[ignore]` テストを削除せず、通常テストと役割分担を明記する。

## Definition of Done
- [ ] 再開条件を満たしている
- [ ] 全 BDD シナリオが自動テストとして実装されパスする
- [ ] 全 feature 組み合わせの check / clippy が通る
- [ ] 既存挙動・公開 API は不変
- [ ] コードレビュー完了
- [ ] ドキュメント（コメント / CHANGELOG 必要時）更新済み
