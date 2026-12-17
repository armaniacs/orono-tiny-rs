# PBI: `recognize_shared` と `recognize_detected_shared` の認識前処理・語彙エラー処理を私有コアへ集約する

## ユーザーストーリー
保守担当者として、`recognize` と `recognize_detected` の語彙チェック・空行早期 return・認識呼び出しの重複を解消してほしい。現在 2 経路で同じエラー生成や前処理が二重管理され、片側だけ文言や順序が変わると契約が乖離するからだ。ただし既存のエラー順序契約は壊さないでほしい。

## ビジネス価値
- 語彙未ロード時のエラー生成と認識呼び出しを単一の私有コアへ集約し、将来の変更点を 1 か所にする。
- 2 経路の既存エラー順序契約（特に空判定・語彙チェック・サイズ検証の順）を回帰テストで固定し、リファクタリングの安全性を高める。
- 公開 API と出力・エラー種別は変更しない。

## 優先度
- 順位: 10 / 12
- RICEスコア: 1.05（Reach=3 / Impact=1 / Confidence=0.7 / Effort=2 SP）
- 根拠: 既存レビュー（`plans/2026-12-16-1843-review-39a8241.md`）の未解消 Medium 指摘。2 経路の順序が異なるため、共通化の設計を誤ると公開挙動を壊すリスクがある。既存回帰テストで固定しやすい。

## BDD受け入れシナリオ

```gherkin
Scenario: recognize_shared の検出後空判定と語彙エラー順序が維持される
  Given 検出結果が空になるページ画像がある
  When recognize_shared を vocab 未ロードのエンジンで実行する
  Then 語彙エラーより先に空の行一覧が返る

Scenario: recognize_detected_shared の空行・語彙・サイズ検証順が維持される
  Given 空の行一覧、または vocab 未ロードかつ上限超過画像がある
  When recognize_detected_shared を実行する
  Then 既存どおり「空行なら空を返す → 語彙チェック → サイズ検証」の順で結果またはエラーになる

Scenario: 語彙チェックと認識呼び出しが 1 か所の私有コアに集約される
  Given 語彙がロード済みのエンジンで通常のページと検出済み行を処理する
  When recognize / recognize_detected を実行する
  Then どちらも同じ私有コア経由で認識され、出力は従来と一致する
```

## 受け入れ基準
- [ ] 語彙未ロード時の `OronoError::Inference("recognition vocabulary is not loaded")` 生成と、検証済みページ＋行を認識コアへ渡す処理を 1 か所の私有ヘルパに集約する
- [ ] `recognize_shared` の契約「0 寸法 → 空、サイズ検証 → 検出（空なら語彙チェックより先に空を返す）→ 語彙チェック → 認識」を維持する
- [ ] `recognize_detected_shared` の契約「空行 → 語彙チェック → サイズ検証 → 行検証 → ルビ除外（空なら RGB 変換前に返す）→ RGB 変換 → 認識」を維持する
- [ ] 既存テストに加え、語彙未ロードのエンジン（`from_backend` テスト経路）で両 API の順序を固定する回帰テストを置く
- [ ] 重複していた前処理・エラー生成が消え、`tokio` 等の新規依存や公開 API 変更がない
- [ ] `recognize_shared` と `recognize_detected_shared` の通常結果が一致する既存テストが通る

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- モック backend + `from_backend`（vocab なし / あり）で `recognize` と `recognize_detected` の公開挙動を確認する。

### 統合テスト
- `src/lib.rs` の既存順序固定テスト（空結果・語彙エラー・上限超過）を確認し、不足する組み合わせを追加する。
- 2 段階 API（`detect` + `recognize_detected`）と 1 度呼び出し API（`recognize`）の出力一致テストを実行する。

### 単体テスト
- 私有コアに渡す前の分岐（空行・語彙なし・サイズ超過・退化 quad・全ルビ除外）を表駆動で確認する。
- 語彙ありの正常ケースで、コアが 1 回だけ認識処理を呼ぶこと（モック backend の呼び出し回数）を確認する。

## 実装アプローチ
- **Red**: 語彙未ロード時の順序契約と、重複解消後に維持すべき組み合わせの回帰テストを先に固定する。
- **Green**: 語彙チェック/エラー生成と認識呼び出しを私有コアへ集約し、各 API は順序を保つ薄いラッパにする。
- **Refactor**: コード重複と不要なクローンを整理する。エラー順序コメントを実験的に明記する。

## 見積もり
2 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。PBI-107（ページ準備の単一化）と `src/lib.rs` / `src/recognize/mod.rs` を共有するため、順次実行を推奨。
- 2 経路の順序は異なるため、無理に 1 つの同じ順序へ統一しない。共通化するのは「語彙チェックのエラー生成」「準備済みページと行を受け取って認識結果を返す処理」に限定し、順序決定は各ラッパに残す。
- `OronoOcr::from_backend` はテスト用に `vocab: None` を許すため、語彙エラー経路は実際に到達可能。
- 既存のエラー文言を変えない。診断テストが文字列に依存している。

## 実装者向け注記

### 現状コードの確認

```bash
sed -n '375,405p' src/lib.rs
sed -n '430,450p' src/lib.rs
grep -n "recognition vocabulary is not loaded" -r src
grep -n "vocabulary\|empty.*order\|error order" src/lib.rs
```

確認済み（2026-12-17）: 未実装。
- `src/lib.rs:374-397` の `recognize_shared` が `do detect → if empty return → vocab check → recognize_lines_on_rgb` を行う。
- `src/lib.rs:432-444` の `recognize_detected_shared` が `if lines.is_empty return → vocab check → recognize_lines` を行う。
- 両箇所で `self.vocab.as_ref().ok_or_else(|| OronoError::Inference("recognition vocabulary is not loaded".to_string()))?` が重複している。
- 既存レビュー `plans/2026-12-16-1843-review-39a8241.md` の未修正 Medium 指摘（Wave 3 で回帰テストが 1 本追加済み）に対応する。

### 実装手順
1. 語彙未ロードエンジンで `recognize`（検出空）と `recognize_detected`（空行 / 上限超過）の順序を固定するテストを追加・確認する。
2. `require_vocab(&self)` 的な私有ヘルパと、検証済みページ＋行を受け取る私有認識コアを定義する。
3. 各ラッパの順序を保ったまま、語彙チェックと認識呼び出しをヘルパ経由にする。
4. 既存の順序テスト・2 段階 API 一致テスト・全必須チェックを実行する。

### 落とし穴
- `recognize_shared` は「検出結果が空なら語彙をチェックせず空を返す」、`recognize_detected_shared` は「行が空なら語彙より先に空を返すが、行が非空なら語彙チェックがサイズ検証より先」という順序を混同しやすい。ヘルパへ移動するタイミングを 1 行ずつ確認する。
- `recognize_lines` 側にも `validate_lines` とルビ除外、RGB 変換前の早期 return がある。PBI-107 の準備関数導入後も、その順序を保つ。
- `recognize_detected` は空行時に画像寸法すら見ずに空を返す既存契約。テスト用 `DynamicImage` の寸法を変えて固定する。
- 語彙エラーは `Inference` variant。PBI-95（構造化エラー）には踏み込まず、既存 variant を維持する。
- `from_loaded_bundle` は必ず `Some(vocab)` を設定するので、通常構築経路では語彙エラーが発生しないこと（到達可能性はテスト用 `from_backend` のみ）を認識しておく。

## Definition of Done
- [ ] 全 BDD シナリオが自動テストとして実装されパスする
- [ ] 語彙エラー処理と認識呼び出しが私有コアに集約されている
- [ ] 既存のエラー順序回帰テストと必須チェックが通る
- [ ] 公開 API・出力・エラー文言は不変
- [ ] コードレビュー完了
- [ ] ドキュメント（コメント / CHANGELOG 必要時）更新済み
