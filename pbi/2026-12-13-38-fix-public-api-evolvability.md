# PBI: 公開 API の将来互換性とエラー可観測性の整備（0.2.0 破壊的変更）

## ユーザーストーリー
下流クレートの開発者として、今後 variant/field が増えても網羅 match が壊れず、エラーから原因パスが分かってほしい、なぜなら 0.x でも下流の破壊的変更を最小にしたいから。そのために今回 1 度だけ破壊的変更を行い、変更点が明示されていてほしい

## ビジネス価値
公開型の SemVer 安全性、Io エラーの調査可能性、巨大バイト列の Debug 出力防止、設定の no-op 沈黙の解消。以後の variant/field 追加（PBI-32〜37 を含む）を非破壊で行える状態にする。

## 決定事項
- 公開型への `#[non_exhaustive]` 付与は必要と判断し、破壊的変更を受け入れる
- 本 PBI を含むリリースのバージョンは 0.2.0（0.1.x からの破壊的変更）
- 現行版（0.1.2）との破壊的変更点の明示を必須とする（Definition of Done に含む）
- 他の PBI（32〜37, 39〜43）で `OronoError` の variant を追加する場合は、本 PBI 完了後に着手するか、同じ 0.2.0 に含める

## BDD受け入れシナリオ

```gherkin
Scenario: 破壊的変更点が移行ガイドに網羅されている
  Given 0.1.2 と 0.2.0 の公開 API（cargo public-api 等の差分）
  When  移行ガイドと CHANGELOG を照合する
  Then  差分の全項目に、変更内容と書き換え例が記載されている

Scenario: 下流が non_exhaustive 型を扱える
  Given OronoError / RuntimeKind を match する下流コード
  When  ワイルドカード付きで 0.2.0 に対してコンパイルする
  Then  成功する

Scenario: OronoConfig を構築できる導線がある
  Given non_exhaustive になった OronoConfig
  When  下流が Default と builder（または setter）で構築する
  Then  構造体リテラルなしで全項目を設定できる

Scenario: Io エラーに path と操作が含まれる
  Given 存在しないモデルディレクトリ
  When  from_dir を呼ぶ
  Then  エラー表示に path と操作名が含まれる

Scenario: ModelBytes の Debug は内容を出力しない
  Given 22MB のバイト列を保持する ModelBundle
  When  {:?} で整形する
  Then  出力は長さ等の要約のみで 1KB 未満

Scenario: tract で intra_threads を指定すると通知される
  Given 既定 feature（tract）で intra_threads=Some(8)
  When  エンジンを構築する
  Then  Err、または文書化された警告で no-op であることが分かる

Scenario: 公開 rustdoc が定数と一致する
  Given 並列度・メモリ予算・係数の定数
  When  rustdoc のリテラル記述を検査する
  Then  定数と一致する（または定数から導出される）
```

## 受け入れ基準
- [x] `OronoError` / `RuntimeKind` / `OronoConfig` に `#[non_exhaustive]` を付与
- [x] `OronoConfig` 用に `Default` と builder（または `with_*`）を提供し、構造体リテラル構築が不要
- [x] `Io` variant に path/operation を保持（variant 形状の変更も破壊的変更として記録）
- [x] ModelBytes の Debug を要約化
- [x] `intra_threads` の tract 時挙動を決定（Err/警告/doc 明記）し、挙動変更なら破壊的変更として記録
- [x] 公開 docs の `docs/` リンクが cargo package で 404 にならない（絶対 URL か本文へ内包）
- [x] 「worker 最大4」「256MiB」「係数6」を定数と doc test 等で同期
- [x] `Cargo.toml` のバージョンを 0.2.0 に更新
- [x] `CHANGELOG.md` に「Breaking changes」節を設け、0.1.2 → 0.2.0 の全破壊的変更を列挙
- [x] 移行ガイド（`docs/migration-0.2.md` 等）に旧→新のコード例を記載。`cargo package` 後の docs.rs からも辿れる配置にする（README か crate-level rustdoc へ内包、または絶対 URL）
- [x] 破壊的変更の列挙は `cargo public-api`（または `cargo semver-checks`）の差分出力を一次情報として作成し、手書きの記憶に頼らない

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 下流を模した `examples/` または `tests/` で、0.2.0 の API だけを使い `_ =>` 付き match と `OronoConfig` builder がコンパイル・動作する

### 統合テスト
- `cargo semver-checks`（または `cargo public-api diff`）で 0.1.2 との差分を出力し、移行ガイドの見出しと突き合わせるスクリプト/CI ステップ
- `cargo package --list` と `cargo doc` で docs リンクが有効

### 単体テスト
- Debug 出力長、Io エラー表示、設定検証、builder の各項目

## 実装アプローチ
- Outside-In。先に方針（本 PBI の決定事項）と ADR を確定
- 差分一覧 → 移行ガイド骨子 → 失敗するテスト → 実装の順
- Red-Green-Refactor を各層で適用

## 見積もり
5 SP（要チームでの見積もり）。大きければ「型属性＋builder＋移行文書」と「Io 文脈・Debug・intra_threads・docs 同期」に分割

## 技術的考慮事項
- 依存関係: なし。PBI-32〜37 で variant を追加する前に着手すると再調整が不要
- テスタビリティ: `cargo doc` の警告を CI で失敗扱いにできるか確認。`cargo-semver-checks` / `cargo-public-api` の導入可否（開発用ツールで、既定ビルドの純 Rust 要件には影響しない）を確認
- 非機能要件: 破壊的変更は本リリースに集約し、以降の追加は非破壊にする

## 実装者向け注記

### 現状コードの確認
```bash
grep -rn "non_exhaustive\|intra_threads\|Io(" src/
```
フェーズ0確認済み: 公開型への `#[non_exhaustive]` は未付与（`finish_non_exhaustive` のみ）。

### 実装手順
1. 0.1.2 の公開 API 差分の基準を取得（`cargo public-api` で 0.1.2 タグを出力）
2. 移行ガイドと CHANGELOG の骨子を作成（Red 相当: 差分と照合して欠落があれば失敗）
3. 型属性 → builder → Io 文脈 → Debug 要約 → intra_threads → docs 同期
4. 差分を再出力し、移行ガイドが全項目を網羅していることを確認
5. バージョンを 0.2.0 に更新

### 落とし穴
- `#[non_exhaustive]` struct は下流で構造体リテラル構築・網羅的な分割代入が不可になる。builder/`Default` の導線を同時に用意しないと下流が詰む
- 破壊的変更を数え漏らさない。型属性以外に `Io` variant の形状変更、`intra_threads` の挙動変更、Debug 出力の変化も記録対象
- 0.2.0 リリース手順（タグ・publish）はユーザーの明示指示があるまで実行しない

## Definition of Done
- [x] 全BDDシナリオが自動テストとしてパスする
- [x] テストカバレッジが基準を満たす（E2E/統合/単体）
- [x] 0.1.2 との公開 API 差分が全て CHANGELOG の Breaking changes と移行ガイドに記載されている
- [x] バージョンが 0.2.0 に更新されている
- [ ] コードレビュー完了
- [x] リファクタリング完了
- [x] ドキュメント更新済み
