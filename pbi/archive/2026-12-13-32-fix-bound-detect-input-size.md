# PBI: 検出入力サイズの上限化（極端アスペクト比画像での allocation abort 防止）

## ユーザーストーリー
ライブラリ利用者として、極端に細長い画像や巨大画像を渡してもプロセスが abort せず `OronoError` が返ってほしい、なぜなら信頼できない入力を扱う OCR サービスで OOM による全体停止を避けたいから

## ビジネス価値
公開 `detect` / `recognize` が任意の `DynamicImage` から到達できる `vec!` 確保失敗（abort）を排除する。測定: 1×100,000,000 画像で abort せず Err を返す。

## BDD受け入れシナリオ

```gherkin
Scenario: 通常サイズの画像は従来どおり処理される
  Given 2480x3508 の頁画像
  When  detect を呼ぶ
  Then  従来と同一の検出結果が返る

Scenario: 極端な画素数の画像は確保前に拒否される
  Given 1x100000000 の画像
  When  detect を呼ぶ
  Then  メモリを確保する前に OronoError（入力サイズ超過）が返る
  And   プロセスは abort しない

Scenario: 上限ちょうどの画像は受理される
  Given 設定上限ちょうどの画素数の画像
  When  detect を呼ぶ
  Then  Err にならない
```

## 受け入れ基準
- [x] letterbox の `axis_taps` / horiz バッファ / `to_rgb8` 確保前に、画素数・各辺の上限を検査する
- [x] 上限は定数で定義し、`OronoConfig` で調整可能にするか否かを決めて rustdoc に記載する
- [x] 既存 golden hash が変化しない
- [x] 既定ビルドは純 Rust のまま

## テスト戦略（t_wadaスタイル）

### E2Eテスト
- 1×N の合成画像で `OronoOcr::recognize` が Err を返す（fake backend）

### 統合テスト
- `detect` 公開 API が上限超過で Err、上限内で Ok

### 単体テスト
- 上限判定関数の境界値（上限-1 / 上限 / 上限+1、幅のみ・高さのみ極端）
- `width * height` のオーバーフロー（u64 で計算）

## 実装アプローチ
- Outside-In: 公開 API の失敗テスト → 検査関数 → 実装
- Red-Green-Refactor を各層で適用

## 見積もり
3 SP（要チームでの見積もり）

## 技術的考慮事項
- 依存関係: なし
- テスタビリティ: 実画像を確保せず、サイズだけで判定できる関数に切り出す
- 非機能要件: 検査は O(1)

## 実装者向け注記

### 現状コードの確認
```bash
grep -rn "axis_taps\|to_rgb8\|vec!\[" src/detect/
```
フェーズ0確認済み: 入力サイズの上限検査は未実装（`MAX_*` 定数・`take(` 等なし）。

### 実装手順
1. 公開 `detect` 経由の Err 期待テストを書く（Red）
2. `src/detect/mod.rs` の入口で `to_rgb8` 前にサイズ検査
3. `OronoError` に入力サイズ超過の表現を追加（PBI-38 の non_exhaustive 方針と整合させる）

### 落とし穴
- `DynamicImage::to_rgb8` 自体が確保するため、検査は変換前に行う
- 上限を厳しくしすぎると正当な高解像度スキャンを拒否する。実測のピークメモリ（PBI-21 の推定式）から逆算する

## DoD 確認メモ（2026-12-14）

- リファクタリング: 入力サイズ検査を `check_input_size` に一本化し、`detect` と `recognize_detected` が共有する（`src/detect/mod.rs`、`src/recognize/mod.rs`）。

## Definition of Done
- [x] 全BDDシナリオが自動テストとしてパスする
- [x] E2E/統合/単体のテストが揃っている
- [x] コードレビュー完了
- [x] リファクタリング完了
- [x] rustdoc 更新済み
