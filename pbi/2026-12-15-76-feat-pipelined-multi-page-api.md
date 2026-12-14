# PBI: 複数ページを検出と認識で重ねて処理する API を追加する

## ユーザーストーリー
PDF や画像フォルダをまとめて OCR するライブラリ利用者として、複数ページを速く処理したい。いまの `recognize` は 1 ページずつ検出と認識を順に行うので、検出の間は認識ワーカーが、認識の間は検出器のプールが遊んでいるからだ。

## ビジネス価値
- 試作では、スループットが 12〜28% 上がった（認識の割合が大きいページほど効く）。テキストは直列処理と一致した。
- 既存の `recognize` は変えず、メソッドを追加するだけで済む。

## BDD受け入れシナリオ

```gherkin
Scenario: 複数ページの結果は 1 ページずつ処理した結果と同じ
  Given 既定設定の OronoOcr とページ画像の列
  When recognize_pages で処理する
  Then ページごとの結果は、同じページを recognize したものと一致する
  And 結果は入力の順に返る

Scenario: ページ数が多いとスループットが上がる
  Given 10 ページ以上の入力
  When recognize_pages と、recognize の繰り返しで処理時間を比べる
  Then recognize_pages の pages/s が 10% 以上高い

Scenario: 途中のページのエラー
  Given 3 ページ目だけが上限を超える大きさの入力
  When recognize_pages で処理する
  Then 3 ページ目の結果は InputTooLarge で、他のページは正常に処理される

Scenario: 空の入力
  When recognize_pages に 0 ページを渡す
  Then 空の結果が返る
```

## 受け入れ基準
- [ ] 公開 API を追加する。案: `OronoOcr::recognize_pages<'a>(&mut self, pages: impl IntoIterator<Item = &'a DynamicImage>) -> Vec<Result<Vec<TextLine>, OronoError>>`。返し方（`Vec` か iterator か、1 ページの失敗で全体を止めるか）を設計で決め、doc に書く
- [ ] 1 つのエンジンの中で、ページ N+1 の検出とページ N の認識を重ねる。エンジンを 2 つ作らない
- [ ] 同時に保持するページは最大 2 ページ（検出済み 1 ページと認識中 1 ページ）にし、ピーク RSS を記録する
- [ ] 検出器 plan（`Arc`）と認識器（`&mut` の plan cache）を同時に使えるよう、`InferenceBackend` の内部を分ける。公開 API は変えない
- [ ] ort ランタイムでの扱いを決める（直列にフォールバックしてもよい）
- [ ] 4 データセットで、`recognize` の繰り返しとのスループットとテキスト一致を記録する

## テスト戦略（t_wadaスタイル）

### 単体（CI）
- 記録用のモック backend で、結果の順序、途中ページのエラー、空入力。
- 同時に保持するページ数が 2 を超えないこと（モックで数える）。

### 実モデル（ignored）
- `recognize_pages` と `recognize` の繰り返しで、全ページのテキストと行数が一致すること。

## 実装アプローチ
- **Red**: モック backend の順序とエラーのテスト。
- **Green**: 検出段と認識段を分け、`std::thread::scope` と容量 1 の `sync_channel` で重ねる（試作 `spike_pipeline` の構成）。
- **Refactor**: `recognize` を `recognize_pages` の 1 ページ版として実装できるかを検討する（出力が変わらないことが前提）。

## 見積もり
5 ストーリーポイント（backend 内部の分割を含む）

## 技術的考慮事項
- 依存関係: 72、73、74 の後に着手すると、重ねたときの効果を最終形で測れる。75 と組み合わせたときの推奨スレッド数もここで測る。
- 試作は検出用と認識用に別々のエンジンを使ったので、メモリは評価していない。1 エンジンで実装すれば、モデルは重複しない。
- 検出と認識が CPU を取り合う。試作の M1 では、それを含めてもスループットが上がった。コア数の少ないホストでは効果が小さい可能性がある。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "pub fn recognize\|pub fn detect\|pub fn recognize_detected" src/lib.rs
grep -n "trait InferenceBackend" -A30 src/backend/mod.rs
```

確認済み（2026-12-15）: 公開メソッドはすべて `&mut self` で 1 ページずつ処理する。検出器 plan は `Arc<TypedRunnableModel>` で、実行に `&mut` は要らない。

## 実測結果（2026-12-15）
`docs/eval/2026-12-15-perf-round2-spike.md` の H7: synthetic で 2.17〜2.21 → 2.47〜2.49 pages/s（+12.1〜14.5%）、drill で 0.95 → 1.21〜1.23 pages/s（+27.3〜28.5%）。H1a + H3 適用後も +11.5〜12.5%。テキストは全ラウンドで一致した。

## Definition of Done
- [ ] README の使い方に追記し、CHANGELOG を更新する
- [ ] CI が通り main にマージされる
