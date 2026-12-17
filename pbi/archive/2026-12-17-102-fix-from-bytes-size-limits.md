# PBI: `from_bytes` にも資産ごとのサイズ上限を適用する

## ユーザーストーリー
信頼できない経路から渡されたモデルバイト列を扱う可能性がある統合開発者として、`from_bytes` でも `from_dir` と同じ資産サイズ上限で早期に拒否してほしい。現在は上限なしで SHA-256 計算や ONNX パースへ進むため、巨大な入力で CPU・メモリを消費させられるからだ。

## ビジネス価値
- `from_dir` と `from_bytes` の入力契約を揃え、巨大モデル・語彙バイト列による意図しないパース負荷を防ぐ。
- `verify_sha256=false` の場合でもサイズ上限は適用され、境界が明確になる。
- 既存の正常入力の挙動・公開 API は変更しない。

## 優先度
- 順位: 3 / 12
- RICEスコア: 1.90（Reach=2 / Impact=1 / Confidence=0.95 / Effort=1 SP）
- 根拠: 既存定数を再利用する 1 SP の防御的修正で、境界テストが容易。

## BDD受け入れシナリオ

```gherkin
Scenario: 上限を超えるモデルバイト列はパース前に拒否される
  Given 検出器モデルの上限バイト数より 1 バイト大きいバイト列がある
  When from_bytes を verify_sha256=false で呼ぶ
  Then ModelFormat エラーが返り、SHA-256 計算や ONNX パースには進まない

Scenario: 語彙ファイルも上限を超えると拒否される
  Given vocab.json の上限バイト数より大きいバイト列がある
  When from_bytes を呼ぶ
  Then ModelFormat エラーが返る

Scenario: 上限ちょうどのバイト列は従来どおり受け入れられる
  Given 各資産が上限バイト数と等しい（または小さい）入力がある
  When from_bytes を呼ぶ
  Then 空ファイル等の既存検査を除き、従来どおり検証・初期化が進む
```

## 受け入れ基準
- [x] `from_bytes` 経路で `DETECTOR_MAX_BYTES` / `RECOGNIZER_MAX_BYTES` / `VOCAB_MAX_BYTES` を各資産に適用し、超過時は読み込み・SHA-256・JSON パース前に拒否する
- [x] 拒否時のエラーは資産名と理由が分かる `OronoError::ModelFormat { file, reason }`（または既存方針と整合する形）で、早期に返る
- [x] 上限ちょうどは受け入れ、上限 +1 は拒否する境界テストを追加する
- [x] 0 バイトの ONNX は従来どおり `ModelFormat`（`file is empty`）で、理由が維持される
- [x] `verify_sha256` の true/false どちらでも上限が適用される
- [x] `from_dir` の既存上限・エラー挙動は変更しない

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- `tests/model_loader.rs` など既存のローダー統合テストで、`from_bytes` の超過入力が `ModelFormat` になり、正常入力の構築が変わらないことを確認する。

### 統合テスト
- `from_bytes`（公開 API）と `ModelBundle::from_bytes`（内部）の両経路で上限境界を確認する。

### 単体テスト
- 上限値を注入できるテストヘルパ（既存 `from_dir_with_reader` / `from_*_with_checksums` と同様のパターン）を追加し、64 MB の実確保を避けつつ上限境界を表駆動で検証する。
- 4 資産それぞれについて上限ちょうど / 上限 +1 を確認する。

## 実装アプローチ
- **Red**: 上限注入可能なテストで、上限 +1 が現状拒否されないことを確認する（または公開 API 相当の小さな上限テストで失敗させる）。
- **Green**: `verify_all_and_parse` または専用の前段検査で資産ごとの上限を検査し、`ModelFormat` を返す。
- **Refactor**: 上限値の対（filename, max_bytes）を単一情報源に近い形に整理し、`from_dir` と重複しないようコメントを揃える。

## 見積もり
1 ストーリーポイント（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし。
- 既存の `from_dir` は `src/loader.rs:140-141`（メタデータ長）と `:151-157`（読み取り中上限）で拒否し、`OronoError::Io`（`InvalidData`）を返す。`from_bytes` はパスを持たないため、`ModelFormat` を採用するか、`Io { operation: ..., path: filename.into(), source }` にするかを実装時に統一する。PBI 内では「資産名が分かる既存の `OronoError`」を満たせばよいが、ドキュメントに選んだ契約を明記する。
- `from_bytes` は借用スライスなので、検査自体は追加メモリを消費しない。
- テストで 64 MB を実確保しないよう、上限を引数で差し替えられる内部関数にする。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "fn from_bytes\|fn verify_all_and_parse\|MAX_BYTES" src/loader.rs src/manifest.rs
```

確認済み（2026-12-17）: 未実装。
- `src/loader.rs:56-61` の `ModelBundle::from_bytes` は `verify_all_and_parse` を直接呼ぶ。
- `src/loader.rs:105-117` の `from_bytes_with_checksums` も同様で、サイズ上限を検査しない。
- `src/loader.rs:182-220` の `verify_all_and_parse` は `check_onnx_not_empty`、任意の SHA-256 検証、`Vocab::from_json_bytes` のみを行う。
- `src/manifest.rs` に `DETECTOR_MAX_BYTES`（64 MiB）、`RECOGNIZER_MAX_BYTES`（64 MiB）、`VOCAB_MAX_BYTES`（8 MiB）がある。
- `from_dir` 側は `read_required_file` / `read_capped` で上限を強制済み。

### 実装手順
1. 資産ごとの上限を検査する内部関数（上限値注入可）を作り、境界テストを追加する（Red）。
2. `verify_all_and_parse` の先頭で上限判定を行い、超過時は資産名付きエラーを返す。
3. 公開 API `OronoOcr::from_bytes` 経由のテストを `tests/model_loader.rs` または `src/loader.rs` に追加する。
4. 選んだエラー契約を rustdoc（`from_bytes`）に記載する。

### 落とし穴
- 検査順序を「空チェック → 上限」または「上限 → 空チェック」のどちらにするか明記する。上限超過の 0 バイトはあり得ないが、0 バイトの既存エラー理由を変えないこと。
- SHA-256 計算は 64 MB 超の入力で余分な時間を使うため、必ず検証より前に上限チェックを置く。
- `from_dir` の挙動・エラー種別をうっかり変えない。`from_bytes` だけの修正に閉じる。
- テスト用上限注入関数が本番の公開 API に漏れないよう `pub(crate)` に留める。

## Definition of Done
- [x] 全 BDD シナリオが自動テストとして実装されパスする
- [x] 4 資産の上限境界テストが追加されている
- [x] 既存テスト・必須チェックが通る
- [x] rustdoc にパスなし入力の上限エラー契約が記載されている
- [x] コードレビュー完了
- [x] ドキュメント（CHANGELOG 必要時）更新済み
