---
title: "純 Rust の日本語 OCR が v0.2.9 で 127 行ページを 2 倍速くした仕組み"
emoji: "📝"
type: "tech"
topics: ["rust", "ocr", "onnx", "パフォーマンス", "日本語"]
published: false
---

<!--
下書きメモ:
- 画像: 「127 行ページを約 2 倍速くしたバッチ分割」の節に
  ![v0.2.9 の密ページ並列化セクション](images/benchmarks-dense-pages.png)
  を置く。スクリーンショットは公開サイトの https://armaniacs.github.io/orono-tiny-rs/benchmarks.html#dense-pages から撮る。
- 公開時は published: true にする。
-->

orono-tiny は、日本語の縦書きと横書きが混在する文書を、行単位で読み取る純 Rust の OCR クレートです。v0.2.9 を 2026-12-30 に公開しました。

v0.2.9 の中心は、密なページの認識バッチを並列実行できるようにしたことです。127 行の長行ページ `long_lines/set127_10` では、ページ中央値が 1102.8 ms から 565.7 ms（-48.7%）、認識中央値が 865.1 ms から 328.0 ms（-62.1%）、ピーク RSS が 495.2 MiB から 405.5 MiB（-18.1%）になりました。検出は 237.4 ms から 238.9 ms（+0.6%）でほぼ変わらず、CER は 0.7489 のまま、127 行 10 ページの出力も一致しています。

リリースノート: https://github.com/armaniacs/orono-tiny-rs/releases/tag/v0.2.9
計測記録: https://github.com/armaniacs/orono-tiny-rs/blob/main/docs/eval/2026-12-30-release-comparison-0.2.9.md
公開ベンチマーク: https://armaniacs.github.io/orono-tiny-rs/benchmarks.html#dense-pages
API ドキュメント: https://docs.rs/orono-tiny/0.2.9/orono_tiny/index.html

## 127 行ページを約 2 倍にしたバッチ分割

これまでの認識器は、同じ形状の行を最大 32 行のバッチにまとめて推論していました。問題は、その 32 行バッチがメモリ予算を使い切ってしまうことです。32 行 × 32 frames の 1 リクエストは、入力とロジットに作業メモリの係数を掛けた見積もりで約 239 MiB になり、256 MiB の inflight 予算のほぼ全部を占めます。その結果、同時に実行できるリクエスト数、つまり inflight window が 1 になり、4 つのバッチが順番待ちのまま直列実行されていました。

v0.2.9 では、すでに inflight 予算で直列化されてしまう同一形状のグループだけを、並列度ぶんのリクエストが予算に収まる大きさに分割します。32 行 × 32 frames なら 8 行ずつの 4 バッチになり、1 リクエストの見積もりは約 60 MiB、4 本で約 240 MiB です。予算の総額は変えずに、4 リクエストを同時に走らせられるようになりました。すでに並列実行できているグループと、小さい混在長グループは従来のバッチ構成を維持しています。

![v0.2.9 の密ページ並列化セクション](images/benchmarks-dense-pages.png)

この変更は、計算量を減らすのではなく、同じ予算の使い方を変えるものです。そのため、もともと並列化しやすい軽いページでは差が小さく、バッチが大きくなって直列化していた密なページほど効果が出ます。計測では、合成 10 頁が -0.5%、32 行ページが -1.6%、127 行ページが -48.7% でした。同じページでバッチを分割しても、モデルへ渡すパディング幅と行の対応は変えていないため、出力テキストと CER は変わっていません。

## tract と ort の逆転

orono-tiny は既定で純 Rust の `tract` を使い、任意 feature で ONNX Runtime の `ort` も選べます。v0.2.4 時点では、127 行ページで `ort` 646.8 ms に対して `tract` 1139.6 ms と、`tract` が 76.2% 遅れていました。v0.2.9 ではバッチ並列化で認識の差が縮み、同じ 3 データセットすべてで `tract` が `ort` を上回りました。

| データセット | ort 4T 1 頁中央値 | tract 1 頁中央値 | tract の差 |
|---|---:|---:|---:|
| synthetic | 338.5 ms | 318.5 ms | -5.9% |
| long_lines/set（32 行） | 369.1 ms | 328.0 ms | -11.1% |
| long_lines/set127_10（127 行） | 627.8 ms | 589.3 ms | -6.1% |

ピーク RSS は `tract` が `ort` の約半分（-51.3〜-57.9%）です。一方、初回ロードは `ort` が 2.5〜2.7 倍速く、synthetic の認識や縦書き単一列の重いページでは `ort` が有利な場面も残ります。標準 3 データセットの CER は一致し、30 ページの出力も一致しました。

## 現在の速度とモデルの軽さ

v0.2.9 の実測は公開ベンチマークにまとめています。Apple M1、release ビルド、既定の `tract` での synthetic 10 頁は、1 頁中央値 332.8 ms、p95 358.3 ms、検出 248.8 ms、認識 83.3 ms、ピーク RSS 311.5 MiB でした。初版の 2356.2 ms から約 7 倍速くなっています。synthetic の平均 CER は 13.83% ですが、これは縦書きルビを含む 5 分類の値です。32 行の長行ページでは平均 CER 0.0000 でした。

モデル 4 ファイルは合計約 21.96 MB です。既定ビルドは OpenCV も ONNX Runtime も使わず、letterbox、PSE、輪郭抽出、回転矩形、射影変換、CTC デコードまでクレート内の純 Rust で完結します。出力は読み順を整えない生の行で、四角形、多角形、縦横の向き、スコアを返します。読み順の整序は呼び出し側に任せる設計です。

## 使い方

```rust
use orono_tiny::{OronoConfig, OronoOcr};

let image = image::open("page.png")?;
let mut ocr = OronoOcr::from_dir("./orono-tiny-models", OronoConfig::default())?;
ocr.warmup()?;

for line in ocr.recognize(&image)? {
    println!("[{:?}] ({:.2}) {}", line.orientation, line.recognition_confidence, line.text);
}
```

モデルは `Mori-kamiyama/orono-tiny` から取得できます。`download` feature を有効にすると、固定リビジョンのモデルを SHA-256 検証つきで取得してキャッシュします。

- 公開サイト: https://armaniacs.github.io/orono-tiny-rs/
- ベンチマーク: https://armaniacs.github.io/orono-tiny-rs/benchmarks.html
- リポジトリ: https://github.com/armaniacs/orono-tiny-rs
- モデル: https://huggingface.co/Mori-kamiyama/orono-tiny

縦書き・横書き混在の日本語文書を、軽量なモデルと純 Rust の1クレートで扱える点が特徴です。まずは手元のページで速度と出力を見てみてください。不具合や再現手順があれば GitHub の Issues へ、使用ページの条件と一緒に報告してもらえると助かります。
