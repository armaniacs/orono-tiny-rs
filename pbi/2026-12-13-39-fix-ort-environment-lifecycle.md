# PBI: ort backend の環境初期化を process 単位で一度だけにする

## ユーザーストーリー
`ort` feature の利用者として、複数のエンジンを作る・一度失敗した後に再試行する、といった操作でも Ort が使い続けられてほしい、なぜなら 1 回の失敗でプロセス寿命の間 Ort が使えなくなるのは運用上致命的だから

## ビジネス価値
マルチワーカー構成（エンジン複数生成）と失敗後の復旧を可能にする。

## BDD受け入れシナリオ

```gherkin
Scenario: 同一プロセスで 2 つ目の Ort エンジンを作れる
  Given 1 つ目の RuntimeKind::Ort エンジンが存在する
  When  2 つ目を構築する
  Then  成功する

Scenario: 壊れたモデルの失敗後も Ort が使える
  Given malformed model で構築に失敗した後
  When  正しいモデルで構築する
  Then  成功する

Scenario: ORT_DYLIB_PATH の優先が文書化されている
  Given 環境変数 ORT_DYLIB_PATH
  When  2 回目以降に別値で構築する
  Then  初回値が使われることが doc に明記されている
```

## 受け入れ基準
- [x] `load_environment()` を process 単位の `SharedInit`（Mutex + clone 共有）で一度だけ実行し結果を共有。失敗はキャッシュせず再試行可能とする方針で決定
- [ ] session/intra_threads エラー経路を通るテストがある（ORT_DYLIB_PATH 未設定でも実行可能な形）。未達: `build_session` は実 `Environment`（ネイティブ dylib）が必要で、fake 注入は未実装

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- ort 環境がある CI でのみ、2 エンジン生成と失敗後復旧（`#[ignore]` + 環境条件）

### 統合テスト
- 環境初期化をトレイト/クロージャ注入にして、成功・失敗・再試行を fake で検証

### 単体テスト
- 初期化ガードの再入・並行呼び出し

## 実装アプローチ
- Outside-In。fake 初期化を注入できる形に先に分離

## 見積もり
3 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。`ort 2.0.0-rc.15` の挙動（per-process CURRENT_ENV）は実測で裏取りする
- テスタビリティ: ネイティブ依存のため既定ビルドでは実行されない。`cargo check --features ort` は必須

## 実装者向け注記

### 現状コードの確認
```bash
grep -n "load_environment\|CURRENT_ENV" src/backend/ort.rs
```
フェーズ0確認済み: backend ごとに呼び出す実装。

### 実装手順
1. 注入可能な初期化抽象 → Red テスト → `OnceLock` 化

### 落とし穴
- rc 版 API は変わり得る。指摘内容（2 個目が失敗）は未再現のため、まず再現テストで事実確認する

## Definition of Done
- [ ] 全BDDシナリオが自動テストとしてパスする（対応環境）
- [x] `cargo check --features ort` 通過（clippy --features ort も通過）
- [ ] コードレビュー完了
- [ ] リファクタリング完了
- [x] ドキュメント更新済み（`ENVIRONMENT` の doc に ORT_DYLIB_PATH は初回成功時のみ参照と明記）

## 実装結果メモ

- 再現状況: ネイティブ ORT dylib がこの環境に無く、実行時の再現は未実施。ただし `ort-2.0.0-rc.15` のソース上、`EnvironmentBuilder::build` は `CURRENT_ENV` が一度でも設定されると（最初の環境を drop した後も）`only one environment is allowed per process` で失敗する。2 個目の失敗はソース読解による裏取りであり、実測ではない。
- 対応: `SharedInit<Environment>` で環境を一度だけ構築して clone 共有。fake を使った単体テスト 4 件（一度のみ実行、失敗後の再試行、init 内 panic 後の復旧、並行呼び出し）が通過。
- 実機 E2E（2 エンジン生成と失敗後復旧）は `#[ignore]` で追加。ORT_DYLIB_PATH とモデルが無いため未実行。
