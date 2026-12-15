# PBI: `PagesOptions::concurrency` の過大値でスレッド生成 panic しないようにする

## ユーザーストーリー
`recognize_pages` を使うライブラリ利用者として、誤った `concurrency`（`usize::MAX` など）を渡しても panic せず、妥当な上限で処理してほしい。設定ミスでプロセスを落としたくないからだ。

## ビジネス価値
- 公開設定値に対する入力検証を揃え、異常値でプロセスが panic する経路をなくす。
- スレッド生成数に上限を設けることで、誤設定時のリソース枯渇も防ぐ。

## BDD受け入れシナリオ

```gherkin
Scenario: 過大な concurrency を指定する
  Given PagesOptions::default().with_concurrency(usize::MAX)
  When recognize_pages で数ページを処理する
  Then panic せず、妥当な上限内のワーカー数で全ページの結果が入力順に返る

Scenario: 0 を指定する
  Given PagesOptions::default().with_concurrency(0)
  When recognize_pages で処理する
  Then 1 ページずつ処理され、結果が返る
```

## 受け入れ基準
- [ ] `PagesOptions::concurrency` の上限を決め、doc に書く（既存のスレッド予算と整合させる。固定上限または `available_parallelism` 基準のどちらにするかを設計で確定する）
- [ ] 上限を超える値は clamp するか `with_concurrency` で正規化し、`recognize_pages` / `recognize_pages_with` が panic しない
- [ ] 過大値・0 を渡す単体テストを `src/pages.rs` に追加し、結果順と件数を確認する
- [ ] `PagesOptions` の rustdoc と README の説明を更新する
- [ ] 公開 API の名前と型は変えない。`0` を `1` 扱いする既存仕様は維持する
- [ ] `cargo fmt --all -- --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test` / `cargo check --no-default-features` が通る

## テスト戦略（t_wadaスタイル）

### 単体（CI）
- `with_concurrency(usize::MAX)` で数ページを処理し、panic せず結果件数と順序が正しいことを確認する。
- `with_concurrency(0)` と境界値（1、上限、上限 + 1）を確認する。
- 生成されるワーカー数が上限を超えないことを、既存の `held_images_never_exceed_concurrency` と同じ方法で確認できるなら確認する。

## 実装アプローチ
- **Red**: 過大な concurrency を渡すテストを追加し、現行のスレッド生成ループで失敗することを確認する。
- **Green**: 上限の定数を導入し、`recognize_pages_with` の実効 concurrency を clamp する。`with_concurrency` の値の扱いは doc とテストで固定する。
- **Refactor**: 既存の `0` の扱いと上限の扱いを 1 つのヘルパーにまとめる。

## 見積もり
1 ストーリーポイント

## 技術的考慮事項
- 依存関係: PBI-80（`PagesOptions`、未マージのローカルブランチ `feat/pbi-80-recognize-pages-api`）。
- `ort` feature ビルドでは既存どおり 1 ページずつ処理する（上限の対象外）。
- 上限値はスレッド予算（検出器最大 4、認識ワーカー最大 4）と整合させる。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "concurrency\|for (worker" src/pages.rs
```

確認済み（2026-12-15）: `src/pages.rs` の 108-112 行目で `options.concurrency.max(1)` だけを計算し、119-150 行目で `0..concurrency` の全ワーカーを `scope.spawn` している。`with_concurrency` に上限はない。

### 実装手順
1. Red: `PagesOptions::default().with_concurrency(usize::MAX)` で `recognize_pages` を呼ぶテストを追加する（小さい mock backend と数ページで、ワーカー生成の段階で panic または極端なスレッド生成になることを確認する）。
2. Green: 実効 concurrency を上限で clamp する定数とヘルパーを追加する。
3. 境界値テストと rustdoc の更新、README の同期を行う。
4. 必須チェックを実行する。

### 落とし穴
- テストで本当に `usize::MAX` 個のスレッドを生成しようとするとマシンを圧迫するので、上限導入前にテストを走らせる際は短いタイムアウトや小さい代用値で Red を確認するか、実効値を返すヘルパーの単体テストを先に書く。
- 上限をテスト用に注入可能にし、テストが実ホストのコア数に依存しないようにする。
- `0` が `1` 扱いになる現行仕様を変えない。

## Definition of Done
- [ ] 境界値テストと既存テストが通り、必須チェックが通る
- [ ] `PagesOptions` の rustdoc と README に上限の説明がある
- [ ] CI が通り main にマージされる
