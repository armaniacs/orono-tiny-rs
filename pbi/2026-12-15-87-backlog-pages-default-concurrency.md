# PBI: `PagesOptions` の既定 concurrency を小コア数ホストで再検討する

## ユーザーストーリー
4 コア以下のホストで `recognize_pages` を使うライブラリ利用者として、既定設定でスレッドが過剰に競合して性能が落ちるのを避けたい。現在の既定 2 は 8 コアの Apple M1 での計測に基づいているからだ。

## ビジネス価値
- 小コア数ホストでの既定性能を実測に基づいて決め、8 コア以外の環境で既定値が逆効果にならないようにする。
- スレッド予算の説明と既定値の根拠を計測で裏付ける。

## 優先度
- 順位: 3 / 6
- RICEスコア: 0.50（Reach=2 / Impact=1 / Confidence=50% / Effort=2 SP）
- 根拠: 4 コア以下のホストで `recognize_pages` の既定 concurrency 2 が過剰割り当てになる可能性への対策。対象は小コア数ホストの利用者に限られ、現在の計測環境（8 コア）では効果を確認できないため、再開条件を満たすまで着手しない。

## BDD受け入れシナリオ

```gherkin
Scenario: 小コア数ホストで既定値の影響を確認する
  Given 4 コア以下に制限したホスト
  When PagesOptions::default() と concurrency = 1 で recognize_pages を実行する
  Then スループットとピーク RSS が計測され、既定値の妥当性が判断されている

Scenario: 決めた方針が doc に反映される
  Given 計測結果
  When README と PagesOptions の rustdoc を読む
  Then ホストのコア数に応じた既定値または推奨する concurrency が書かれている
```

## 受け入れ基準
- [ ] 4 コア相当の環境（コア制限や E コアのみの実行など）で、concurrency 1 と 2 のスループットとピーク RSS を `scripts/bench_ab.py` または同等の interleaved 計測で測り、`docs/eval/` に記録する
- [ ] 計測結果に基づき、既定値を `available_parallelism` から導出するか固定 2 を維持するかを決める。変える場合は公開 API の名前・型を変えずに既定値だけを見直し、doc と CHANGELOG を更新する
- [ ] 変えない場合も、小コア数ホストでの推奨値を README のスレッド予算に追記する
- [ ] 既存の `PagesOptions` のテストと必須チェックが通る

## テスト戦略（t_wadaスタイル）

### 計測（手動・記録）
- 4 コア以下に制限した環境で synthetic と drill を concurrency 1 / 2 で計測し、ページ中央値・スループット・ピーク RSS を比較する。

### 単体（CI）
- 既定値を `available_parallelism` から導出する場合は、並列度を引数に取る純粋な関数にして表駆動テストを追加する（1、2、4、8、64 コアなど）。
- 固定 2 を維持する場合は既存の `Default` のテストを維持する。

## 実装アプローチ
- まず計測して判断し、その後必要なら実装する（スパイク先行的）。
- **Red**: 既定値を導出する場合のみ、決めた境界の表駆動テストを追加する。
- **Green**: 既定値を実装し、doc を更新する。

## 見積もり
2 ストーリーポイント

## 技術的考慮事項
- 依存関係: PBI-80（`PagesOptions`、未マージのローカルブランチ `feat/pbi-80-recognize-pages-api`）。
- 再開条件: 4 コア以下の実機、またはコア数を制限できる計測環境が使えること。
- `available_parallelism` の値をテストで差し替える設計にする場合は、内部関数への引数注入で行い、環境変数などのテスト用フックを公開 API に出さない。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "DEFAULT_PAGE_CONCURRENCY\|concurrency" src/pages.rs
grep -n "スレッド予算\|同時に処理するページ数" README.md
```

確認済み（2026-12-15）: `src/pages.rs` の `DEFAULT_PAGE_CONCURRENCY` は `2` 固定で、README のスレッド予算の節も 8 コアの目安として 2 ページ同時を挙げている。PBI-80 の計測は Apple M1（8 コア）のみ。

### 実装手順
1. 4 コア以下相当の環境で、既存の同時処理計測スクリプトと同じ条件（画像読み込み済み、ウォームアップ後、interleaved、3 ラウンド）で concurrency 1 / 2 を測る。
2. 結果を `docs/eval/2026-12-15-perf-round2-results.md`（または後続の計測記録）に追記する。
3. 固定 2 を維持するか、並列度から既定値を導出するかを決める。
4. 決めた内容を `src/pages.rs`、README、CHANGELOG に反映する。
5. 必須チェックを実行する。

### 落とし穴
- 計測中に他のビルドやテストを同時に走らせない（ノイズ幅 ±2% を超える揺れの原因になる）。
- `available_parallelism` はコンテナや macOS の E コア構成で実際の使えるコア数と一致しないことがある。既定値を導出する場合は、その環境での制限の挙動を確認する。
- 公開 API の既定値変更は利用者の挙動を変えるため、計測結果と理由を PR と CHANGELOG に明記する。

## Definition of Done
- [ ] 小コア数環境の計測結果が `docs/eval/` に記録されている
- [ ] 既定値の方針が実装・doc・CHANGELOG に反映され、必須チェックが通る
- [ ] CI が通り main にマージされる
