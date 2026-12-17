# orono-tiny-rs

日本語の縦書き・横書き混在文書向け軽量 OCR モデル群「[Orono Tiny](https://huggingface.co/Mori-kamiyama/orono-tiny)」の独立 Rust クレート実装（`orono-tiny` v0.2.6）です。

> 現在のステータス: **v0.2.6（PBI-001〜109 のうち PBI-053・061・062・087・095 を除き完了。PBI-110・111 は再開条件待ちの backlog。残る 7 件の状況は [PBI 台帳](https://github.com/armaniacs/orono-tiny-rs/blob/main/pbi/README.md) を参照）**。設計の詳細は [設計書](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/superpowers/specs/2026-12-12-orono-tiny-rs-design.md)、変更履歴は [CHANGELOG.md](CHANGELOG.md)、`pdfukei` 連携手順は [docs/pdfukei-integration.md](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/pdfukei-integration.md) を参照してください。

## 特徴

- **縦書き・横書き混在対応**: 行検出器 `koume_int8_light.onnx` と縦横別行認識器 `kibinago_v_int8.onnx` / `kibinago_h_int8.onnx` の 2 段階パイプライン
- **軽量モデル（合計 約 21.96 MB）**: 検出・縦認識・横認識・語彙（8,707 文字 + CTC blank）の 4 ファイル合計で 30 MB 未満
- **純 Rust 既定ビルド**: 既定ビルドは純 Rust で完結（C/C++・OpenCV・ONNX Runtime・OpenSSL・`tokio` 非依存）。ネイティブ高速化（`ort`）や自動ダウンロード（`download`）は任意の Cargo feature で分離
- **OpenCV 非依存の前処理・後処理**: Letterbox・PSE・輪郭抽出・最小外接回転矩形・射影変換・CTC デコードを純 Rust で実装
- **読み順整序は呼び出し側へ委譲**: 検出・認識した生の行（`quad`、`polygon`、`orientation`、スコア付き）を返し、既存のレイアウト整序エンジン（例: `pdfukei`）と疎結合に統合可能
- **オフライン優先＋SHA-256 検証**: 既定でローカルディレクトリまたはメモリ上のバイト列からモデルを読み込み、公式マニフェストの固定 SHA-256 と照合

## Cargo Features

| Feature | 既定 | 概要 | 追加依存 |
|---|---|---|---|
| `tract` | **ON** | 純 Rust ONNX 推論バックエンド | `tract-onnx` |
| `ort` | OFF | ネイティブ ONNX Runtime 推論（動的ロード・`ORT_DYLIB_PATH`） | `ort` (`load-dynamic`) |
| `download` | OFF | Hugging Face 固定リビジョン初回自動取得＋SHA-256 検証キャッシュ | `ureq` + `rustls`（OpenSSL・`tokio` 非依存） |

## 使い方

```rust
use orono_tiny::{OronoConfig, OronoOcr};

let image = image::open("page.png")?;
let mut ocr = OronoOcr::from_dir("./orono-tiny-models", OronoConfig::default())?;
ocr.warmup()?;

let lines = ocr.recognize(&image)?;
for line in lines {
    println!(
        "[{:?}] ({:.2}/{:.2}) {}",
        line.orientation,
        line.detection_score,
        line.recognition_confidence,
        line.text
    );
}
```

検出と認識を分けて呼び出す 2 段階 API（`detect` / `recognize_detected`）も提供します。`pdfukei` の `OcrBackend` へ接続する実装例は [`docs/pdfukei-integration.md`](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/pdfukei-integration.md) および [`examples/pdfukei_adapter.rs`](examples/pdfukei_adapter.rs) を参照してください。

### 複数のページを同時に処理する

`OronoOcr` は `Send + Sync` なので、1 つのエンジンを `Arc` などで共有し、複数スレッドから `recognize_shared` / `detect_shared` / `recognize_detected_shared` を呼べます。既存の `&mut self` メソッドは同じ処理への薄いラッパです。

```rust
use std::sync::Arc;
use orono_tiny::{OronoConfig, OronoOcr};

let mut ocr = OronoOcr::from_dir("./orono-tiny-models", OronoConfig::default())?;
ocr.warmup()?;
let ocr = Arc::new(ocr);

let pages = vec![image::open("page1.png")?, image::open("page2.png")?];
let results: Vec<_> = std::thread::scope(|scope| {
    let handles: Vec<_> = pages
        .iter()
        .map(|page| {
            let ocr = Arc::clone(&ocr);
            scope.spawn(move || ocr.recognize_shared(page))
        })
        .collect();
    handles
        .into_iter()
        .map(|handle| handle.join().expect("worker must not panic"))
        .collect()
});
```

- 複数ページを同時に処理するための便利 API（`recognize_pages` / `recognize_pages_with`）もあります。`std::thread::scope` で実装しているので `'static` な入力を要求せず、結果は入力順に返ります。既定の同時数は 2 です（`PagesOptions::default().with_concurrency(n)` で変更、`0` は `1` 扱いで、ホストの利用可能並列度を上限として clamp されます）。`Vec<DynamicImage>` のように事前に全画像を読み込んだコレクションを渡した場合、その画像は concurrency に関係なく既にメモリ上にあります。1 ページの失敗（サイズ超過やバックエンドの panic）はそのページの `Err` になり、他のページは続行します。`recognize_pages_with` のコールバックは呼び出しスレッドで完了順に呼ばれ、`ControlFlow::Break` を返すと新しいページの着手を止め、処理中のページの完了を待って戻ります。

```rust
use orono_tiny::{OronoConfig, OronoOcr, PagesOptions};

let mut ocr = OronoOcr::from_dir("./orono-tiny-models", OronoConfig::default())?;
ocr.warmup()?;
let pages = vec![image::open("page1.png")?, image::open("page2.png")?];
let options = PagesOptions::default().with_concurrency(2);
for (index, result) in ocr.recognize_pages(pages.iter(), &options).into_iter().enumerate() {
    match result {
        Ok(lines) => println!("page {index}: {} lines", lines.len()),
        Err(err) => eprintln!("page {index}: {err}"),
    }
}
```

- `plan_cache_capacity` を `Some(n)`（n > 0）にした場合は、従来どおり認識器の呼び出しが内部 Mutex で直列化されます。並列化の対象は既定の容量 0 の経路です。
- 推論を内部で直列化するバックエンド（`ort` バックエンドなど）では、`recognize_pages` は `concurrency` の値に関係なく 1 ページずつ順に処理します。`ort` feature を有効にしたビルドでも、実行時に `RuntimeKind::Tract` を選んでいれば `concurrency` に従って複数ページを並列処理します。

### スレッド予算

既定では、エンジン 1 つあたりの内部スレッドを検出と認識で次のように抑えています。

- 検出器のプール: 最大 4 スレッド（`OronoConfig::detector_threads` で変更可。`1` はプールなし）
- 認識ワーカー: 1 ページあたり最大 4 スレッド

1 つのエンジンを共有してページを同時に処理すると、検出器のプールは全ページで共有されますが、ページごとの認識ワーカーは独立に動きます。スレッド数の目安は「検出器プール（最大 4）+ 同時に処理するページ数 × 4（認識ワーカー）」です。たとえば 8 コアのホストでは 2 ページ同時が目安になります。複数のエンジンを並べる場合は、エンジンごとに同じ予算がかかるので、`with_detector_threads` を下げるなどして合計がコアを超えないようにしてください。

## 推論ランタイムと実測ベンチマーク（合成 5 分類・`--release`）

Apple M1 (`macos` / `aarch64`) における権利クリアな合成 10 頁（`1200x1600`、`--release`、`--warmup 1 --runs 2`）での実測サマリです。詳細なカテゴリ別数値・再現手順・ルビ観察所見・ローカル実スキャン対 PP-OCRv6 比較手順は [評価レポート](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-12-ppocrv6-comparison.md) を参照してください。

| ランタイム | 初回ロード (ms) | 非ルビ 4 分類平均 CER (8 頁) | 1 頁中央値 (ms) | 1 頁 p95 (ms) |
|---|---:|---:|---:|---:|
| `tract`（既定・純 Rust） | 1169.5 | 0.40% | 2356.2 | 2449.0 |
| `ort`（`--features ort`, 4 スレッド, ORT 1.25.1） | 262.7 | 0.40% | 675.6 | 832.0 |

- `tract` と `ort` の CER 差分は全 10 頁で **0.00pt**（`horizontal` 0.00%、`vertical_two_col` 0.34%、`mixed` 0.41%、`vertical_single` 0.84%）。
- ランタイム選定の経緯と INT8 ONNX 演算子検査結果は [ADR 0001](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/adr/0001-runtime-selection.md) を参照してください。
- 上の表は 2026-12-12 時点の計測です。現行の `tract` の速度・メモリ・ロード時間は [チューニング計測記録](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-15-tuning-round.md) にあります。
- `tract` の既定はメモリ優先で、認識器の固定形状 plan をキャッシュしません。同じレイアウトのページを大量に処理するなど速度を優先する場合は、`OronoConfig::default().with_plan_cache_capacity(Some(32))` を指定してください。メモリ消費は増えます。
- 検出器のスレッド数は既定で、ホストの並列度を 1〜4 に収めた値です。空いているコアがある場合は `OronoConfig::default().with_detector_threads(Some(8))` のように指定できます（`tract` のみ、`1` はプールなしの単一スレッド）。Apple M1 では 8 スレッドで検出が約 7%、ページ全体が約 6% 短くなりました。複数のエンジンを同時に動かすときは、スレッドの合計がコアを超えないようにしてください。
- ルビ（振り仮名）行を任意で除外できます。`OronoConfig::default().with_exclude_ruby_lines(true)` を指定すると、本文行に平行かつ隣接して走り、幅と長さが本文行より明らかに小さい行だけを幾何関係で除きます（既定は無効）。4 データセット 46 ページの評価では、合成 `vertical_ruby` の CER が 0.6757 から 0.0000 に下がり、他の 44 ページの出力は変わりませんでした。特殊なレイアウトでは本文行を落とす可能性があるため、既定では有効にしません。
- 速度・メモリを優先する場合は、`OronoConfig::default().with_exact_frame_width(true)` で認識器を行ごとの本来のフレーム幅で推論できます（既定は 8 フレームのバケット）。127 行ページの A/B ではページ中央値 -32.0%、ピーク RSS -27.4%、認識 -41.8% でした。信頼できる正解のある 3 データセット 30 ページでは出力と CER が既定と同じでしたが、drill 16 ページ中 10 ページで出力が変わっています。短い行の末尾文字が変わり得るため出力は既定と一致する保証がなく、固定形状 plan キャッシュ（`plan_cache_capacity` が 1 以上）との併用は設定エラーになります。

## 性能を引き出すビルド設定

ライブラリの `Cargo.toml` にある profile は利用側クレートのビルドには反映されません。速度を優先する場合は、利用側アプリの `Cargo.toml` に次の設定を追加してください。

### release ビルドで LTO を有効にする

```toml
[profile.release]
lto = "fat"
codegen-units = 1
```

Apple M1（macOS arm64、既定 feature、synthetic 10 ページ、interleaved A/B 3 ラウンド、`--warmup 1 --runs 3`）での計測値:

| 指標 | 既定 | LTO あり | 差 |
|---|---:|---:|---:|
| ロード (ms) | 443.7 | 414.0 | -6.7% |
| ページ中央値 (ms) | 451.8 | 427.9 | -5.3% |
| 検出 中央値 (ms) | 352.0 | 334.9 | -4.9% |
| 認識 中央値 (ms) | 99.8 | 92.6 | -7.3% |
| ピーク RSS (MiB) | 297.8 | 294.0 | -1.3% |

出力は 10/10 ページで一致しました。クリーンビルドのビルド時間は約 5.5 分（LTO なしより長くなります）。ホストや条件が異なる環境で同じ効果が得られることは保証しません。

### デバッグビルドで依存クレートだけ最適化する

```toml
[profile.dev.package."*"]
opt-level = 3
```

デバッグビルド（`cargo build`）では `tract` が最適化されず、synthetic の 1 ページ（cold、1 回）に約 9.0 秒かかります。上の設定で依存クレートだけを最適化すると約 1.1 秒になりました（自分のクレートはデバッグ情報つきのままです）。

| ビルド | ロード | 検出 | 認識 | ページ合計 |
|---|---:|---:|---:|---:|
| `cargo build`（dev） | 5030 ms | 5568 ms | 3455 ms | 9023 ms |
| dev + 依存クレートを最適化 | 531 ms | 668 ms | 470 ms | 1137 ms |

計測の詳細は [`docs/eval/2026-12-15-perf-round2-spike.md`](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-15-perf-round2-spike.md) の H8 を参照してください。

## モデルの入手と検証

本リポジトリはモデル重みバイナリを同梱しません。以下の 4 ファイルを [Hugging Face (`Mori-kamiyama/orono-tiny`)](https://huggingface.co/Mori-kamiyama/orono-tiny) から取得してディレクトリに配置するか、任意の `download` feature 経由で取得します。

- `koume_int8_light.onnx`（9.59 MB）
- `kibinago_v_int8.onnx`（6.16 MB）
- `kibinago_h_int8.onnx`（6.16 MB）
- `vocab.json`（51.8 KB）

### 手動取得（既定・完全オフライン）

```sh
hf download Mori-kamiyama/orono-tiny \
  koume_int8_light.onnx kibinago_v_int8.onnx kibinago_h_int8.onnx vocab.json \
  --local-dir ./orono-tiny-models
```

既定ではロード時に公式 `manifest.json` 準拠の SHA-256 ダイジェストを自動検証します。

### 自動取得（任意 `--features download`）

`download` feature を有効にすると、Hugging Face の固定コミットリビジョン（`c099dc2d03286baaf9605e90c12b2843df8b488c`）から初回取得→同一ディレクトリ `.part` 一時書き込み→SHA-256 検証→アトミックリネームでキャッシュへ保存します。2 回目以降はキャッシュが検証済みであればネットワーク通信なしでロードされます。

```rust
#[cfg(feature = "download")]
let mut ocr = orono_tiny::OronoOcr::from_pretrained(None, orono_tiny::OronoConfig::default())?;
```

キャッシュディレクトリの解決優先順位:

1. `from_pretrained(Some(dir), ...)` の明示引数
2. 環境変数 `ORONO_CACHE_DIR`
3. OS 標準キャッシュ配下（`<os_cache>/orono-tiny/<revision>`）

取得時の制限:

- 本文は 1 ファイルあたり 256 MiB まで。`Content-Length` を信用せず、実際に読んだバイト数で打ち切ります。宣言長と受信長が違う場合は途中切れとして失敗します。
- リダイレクトは、要求元ホストと `*.cdn.hf.co` にだけ従います。userinfo（`@`）やバックスラッシュを含む宛先、https から http への降格は拒否します。
- 保存先のファイル名は単一のパス要素に限ります。検証に失敗した `.part` は残しません。

## 制限事項（上流モデル仕様）

- 日本語の活字文書向けです。手書き・くずし字・縁取り装飾文字・表の構造復元・数式の LaTeX 化は対象外です。
- 図・表・数式の領域を誤って行として検出する場合があります。
- ルビ（ふりがな）付きの縦書きページでは、本文行は保全される一方でルビ文字列が独立した細い縦書き行として検出される傾向があります（呼び出し側での行幅フィルタ方針は [評価レポート](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-12-ppocrv6-comparison.md) および [`docs/pdfukei-integration.md`](https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/pdfukei-integration.md) を参照）。
- 読み順の整序（XY-Cut / Koruri）は本クレートに含みません。

## ライセンスと帰属

- 本リポジトリのコードは **MIT License** または **Apache License 2.0** のデュアルライセンス（`MIT OR Apache-2.0`）です。詳細は [LICENSE-MIT](LICENSE-MIT) および [LICENSE-APACHE](LICENSE-APACHE) を参照してください。
- 上流の推論参照コード（[Mori-kamiyama/orono-ocr](https://github.com/Mori-kamiyama/orono-ocr)）およびモデル重み（[Mori-kamiyama/orono-tiny](https://huggingface.co/Mori-kamiyama/orono-tiny)）は MIT License で配布されています。
- 第三者コード・初期重み・学習データの来歴や利用条件（日本国著作権法第30条の4に関する注記等）については [NOTICE](NOTICE) および上流の `DATASETS.md` を必ず確認してください。

## コントリビューション・セキュリティ

- コントリビューション手順は [CONTRIBUTING.md](CONTRIBUTING.md) を参照してください。個人情報や権利未処理の実スキャン画像をリポジトリや PR に含めないでください。
- セキュリティ報告は [SECURITY.md](SECURITY.md) を参照してください。
