# PBI: 認識器のロードを 1 回のパースと遅延 fallback にして初期化を速くする

## ユーザーストーリー
ライブラリ利用者として、`OronoOcr::from_dir` / `from_bytes` を速く終えたい。いまは認識器 1 つにつき ONNX を 2 回パースし、ほとんど使われないシンボリック fallback plan までロード時に最適化しているからだ。

## ビジネス価値
- CLI や短命プロセスで毎回払う初期化時間を減らす。
- 使われない fallback plan の常駐メモリを、必要になるまで持たない。

## BDD受け入れシナリオ

```gherkin
Scenario: ロード時に fallback plan を作らない
  Given 公式モデル
  When OronoOcr::from_dir でロードする
  Then 認識器の ONNX パースは 1 回ずつで、シンボリック fallback plan は未構築のまま
  And ロード時間がベースラインよりノイズ幅を超えて短くなる

Scenario: concretize に失敗した形状では従来どおり fallback で推論する
  Given 固定形状 plan を作れない入力
  When 認識する
  Then その時点で fallback plan が 1 度だけ構築され、結果は従来と同じ
```

## 受け入れ基準
- [ ] 認識器ごとのパースを 1 回にし、fallback 用には型付けとデクラッタ前の `InferenceModel` を保持する
- [ ] fallback plan を `OnceLock` で初回利用時に構築する（並列ワーカーから同時に要求されても 1 回）
- [ ] 遅延構築の経路を通すテストを追加する
- [ ] interleaved A/B でロード時間・ピーク RSS・出力一致を記録する

## テスト戦略（t_wadaスタイル）

### 実モデル（ignored）
- `real_models_concretize_every_probed_shape` など既存の plan 系テストが通る。
- 固定形状 plan を渡さない経路で fallback が構築され、結果が固定形状 plan の結果と一致する。

### 単体
- 遅延セルの初期化が 1 回であること。

## 実装アプローチ
- **Red**: fallback が未構築であることを確かめるテスト（ロード直後）と、fallback 経路で推論できるテスト。
- **Green**: `recognizer_fallback: [SharedPlan; 2]` を、パース済みモデルと `OnceLock<SharedPlan>` の組に置き換える。
- **Refactor**: 構築失敗時のエラー伝播を既存のメッセージに揃える。

## 見積もり
3 ストーリーポイント

## 技術的考慮事項
- 依存関係: 63
- ADR 0001 によると、シンボリック plan の最適化は認識器 1 つあたり 274〜669 ms。PBI-61 は 1000 形状を probe して concretize 失敗 0 件を確認している。
- `InferenceModel` の clone はプロトコルバッファの再パースより軽い見込みだが、実測で確かめる。

## 実装者向け注記

### 現状コードの確認

```bash
grep -n "fn load_recognizer" -A24 src/backend/tract.rs
```

確認済み（2026-12-15）: `parse()` を 2 回呼び、2 回目を `into_optimized().into_runnable()` で fallback にしている。

### 落とし穴
- fallback の構築失敗は、従来ロード時に `BackendInit` として出ていた。遅延化すると推論時の `Inference` エラーになる。公式モデルでは起きないが、挙動差として CHANGELOG に書く。

## Definition of Done
- [ ] A/B 結果を評価記録と CHANGELOG に反映し、CI が通り main にマージされる
