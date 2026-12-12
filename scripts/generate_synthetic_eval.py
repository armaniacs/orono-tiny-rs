#!/usr/bin/env python3
"""Generate rights-cleared synthetic Japanese evaluation pages for `eval_bench`.

Produces 5 categories (2 pages each, 10 pages total) under `--output-dir`
(default: `eval-local/synthetic`, which is excluded via `.gitignore`):
  - `vertical_single`: single-column vertical Japanese text
  - `vertical_two_col`: two-tier vertical Japanese columns (upper + lower)
  - `horizontal`: horizontal Japanese prose with headings, ASCII, and digits
  - `mixed`: horizontal header/title + vertical body columns
  - `vertical_ruby`: vertical Japanese text with furigana (ruby) kana beside kanji

Usage:
  python3 scripts/generate_synthetic_eval.py
  python3 scripts/generate_synthetic_eval.py --output-dir eval-local/synthetic --font /path/to/font.ttc
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import unicodedata
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

PAGE_W = 1200
PAGE_H = 1600
BG_COLOR = (255, 255, 255)
INK_COLOR = (20, 20, 20)

ROTATE_CHARS = set("ー「」『』（）()【】〜～─━…")
PUNCT_OFFSET_CHARS = set("。、")


def find_japanese_font() -> str:
    """Discover a usable Japanese system font across macOS, Linux, and Windows."""
    mac_dirs = ["/System/Library/Fonts", "/Library/Fonts", "/System/Library/Fonts/Supplemental"]
    preferred_keywords = [
        "ヒラギノ明朝 ProN",
        "ヒラギノ角ゴシック W3",
        "ヒラギノ角ゴシック W4",
        "Hiragino Sans GB",
        "YuMincho",
        "Arial Unicode",
    ]
    for kw in preferred_keywords:
        for d in mac_dirs:
            if not os.path.isdir(d):
                continue
            for entry in sorted(os.listdir(d)):
                if kw in unicodedata.normalize("NFC", entry):
                    candidate = os.path.join(d, entry)
                    if os.path.isfile(candidate):
                        return candidate

    static_candidates = [
        "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSerifCJK-Regular.ttc",
        "/usr/share/fonts/truetype/fonts-japanese-mincho.ttf",
        "/usr/share/fonts/opentype/ipafont-mincho/ipam.ttf",
        "C:/Windows/Fonts/yumin.ttf",
        "C:/Windows/Fonts/msgothic.ttc",
        "C:/Windows/Fonts/meiryo.ttc",
    ]
    for path in static_candidates:
        if os.path.isfile(path):
            return path

    raise RuntimeError(
        "No Japanese system font found. Pass `--font /path/to/japanese-font.ttf`."
    )


def draw_vertical_char(
    canvas: Image.Image,
    draw: ImageDraw.ImageDraw,
    ch: str,
    x: int,
    y: int,
    font: ImageFont.FreeTypeFont,
    size: int,
) -> None:
    if ch in ROTATE_CHARS:
        tile = Image.new("RGBA", (size + 12, size + 12), (255, 255, 255, 0))
        td = ImageDraw.Draw(tile)
        bbox = td.textbbox((0, 0), ch, font=font)
        gw = bbox[2] - bbox[0]
        gh = bbox[3] - bbox[1]
        tx = (size + 12 - gw) // 2 - bbox[0]
        ty = (size + 12 - gh) // 2 - bbox[1]
        td.text((tx, ty), ch, font=font, fill=INK_COLOR + (255,))
        rotated = tile.rotate(-90, expand=False)
        canvas.paste(rotated, (x - 6, y - 6), rotated)
    elif ch in PUNCT_OFFSET_CHARS:
        draw.text((x + int(size * 0.52), y - int(size * 0.38)), ch, font=font, fill=INK_COLOR)
    else:
        draw.text((x, y), ch, font=font, fill=INK_COLOR)


def draw_vertical_column(
    canvas: Image.Image,
    draw: ImageDraw.ImageDraw,
    text: str,
    x: int,
    y_start: int,
    font: ImageFont.FreeTypeFont,
    size: int,
    step_y: int,
    ruby_spans: list[tuple[int, int, str]] | None = None,
    ruby_font: ImageFont.FreeTypeFont | None = None,
    ruby_size: int = 18,
) -> None:
    for idx, ch in enumerate(text):
        cy = y_start + idx * step_y
        draw_vertical_char(canvas, draw, ch, x, cy, font, size)

    if ruby_spans and ruby_font is not None:
        ruby_x = x + size + 4
        ruby_step = int(ruby_size * 1.08)
        for start_idx, end_idx, ruby_text in ruby_spans:
            span_top = y_start + start_idx * step_y
            span_bottom = y_start + (end_idx - 1) * step_y + size
            span_center = (span_top + span_bottom) / 2.0
            ruby_total_h = len(ruby_text) * ruby_step
            ry_start = int(round(span_center - ruby_total_h / 2.0))
            for r_i, r_ch in enumerate(ruby_text):
                draw_vertical_char(
                    canvas,
                    draw,
                    r_ch,
                    ruby_x,
                    ry_start + r_i * ruby_step,
                    ruby_font,
                    ruby_size,
                )


def save_page(
    out_dir: Path,
    category: str,
    page_id: str,
    img: Image.Image,
    gt_lines: list[str],
    meta: dict | None = None,
) -> None:
    cat_dir = out_dir / category
    cat_dir.mkdir(parents=True, exist_ok=True)
    img.save(cat_dir / f"{page_id}.png")
    (cat_dir / f"{page_id}.txt").write_text("\n".join(gt_lines) + "\n", encoding="utf-8")
    if meta is not None:
        (cat_dir / f"{page_id}.meta.json").write_text(
            json.dumps(meta, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
        )


def generate_vertical_single(out_dir: Path, font_path: str) -> None:
    size = 42
    step_y = 48
    col_step = 88
    font = ImageFont.truetype(font_path, size)

    pages = [
        [
            "静かな朝の図書館で古い印刷物をめくる。",
            "縦書きの活字は右から左へと整然と並び、",
            "季節の移ろいや山の景色を穏やかに伝える。",
            "紙の質感と墨の濃淡は長い年月を経ても",
            "読む人の心に確かな余韻を残してくれる。",
            "記録を守り次代へ渡す営みは尊い。",
        ],
        [
            "秋の風が窓辺を通り抜け机上の原稿を揺らす。",
            "新しい文字認識の技術は縦書きと横書きの",
            "両方を正確に読み分けることが求められる。",
            "句読点や括弧の位置を保ったまま文字列へ",
            "変換できれば調査や検索の効率は大きく高まる。",
            "地道な検証の積み重ねが品質を支える。",
        ],
    ]

    for i, lines in enumerate(pages, start=1):
        img = Image.new("RGB", (PAGE_W, PAGE_H), BG_COLOR)
        draw = ImageDraw.Draw(img)
        start_x = PAGE_W - 180
        for col_idx, line in enumerate(lines):
            draw_vertical_column(img, draw, line, start_x - col_idx * col_step, 140, font, size, step_y)
        save_page(out_dir, "vertical_single", f"page_{i:02d}", img, lines)


def generate_vertical_two_col(out_dir: Path, font_path: str) -> None:
    size = 34
    step_y = 38
    col_step = 90
    font = ImageFont.truetype(font_path, size)

    pages = [
        (
            [
                "上段の文章は新聞や辞典のよう",
                "短い行を右から左へ並べて組む。",
                "見出しと本文の境界を明瞭に保つ",
                "視線の移動が自然になり読みやすい",
                "段落ごとの余白も重要な要素だ。",
            ],
            [
                "下段では上段に続く解説を記す。",
                "二段組では上段を読み終えてから",
                "下段の右端へ移るのが標準だ。",
                "行検出器は各段の行を独立抽出し",
                "後段の整序処理へ座標を渡す。",
            ],
        ),
        (
            [
                "日本の書籍は長い歴史の中で縦書",
                "組版規則を洗練させてきた背景が",
                "二段組は限られた紙幅に情報を",
                "収めつつ一行の長さを抑える。",
                "学術誌や文庫解説で広く使われる",
            ],
            [
                "電子化を進める際にはスキャン画",
                "解像度や傾きだけでなく段構成を",
                "安定して扱える評価指標が要る。",
                "同じ条件で複数の認識器を比べ",
                "長所と課題を客観的に把握する。",
            ],
        ),
    ]

    for i, (upper, lower) in enumerate(pages, start=1):
        img = Image.new("RGB", (PAGE_W, PAGE_H), BG_COLOR)
        draw = ImageDraw.Draw(img)
        start_x = PAGE_W - 180
        # Upper tier: y = 90 .. ~698; Gutter: ~200px whitespace; Lower tier: y = 900 .. ~1508
        for col_idx, line in enumerate(upper):
            draw_vertical_column(img, draw, line, start_x - col_idx * col_step, 90, font, size, step_y)
        for col_idx, line in enumerate(lower):
            draw_vertical_column(img, draw, line, start_x - col_idx * col_step, 900, font, size, step_y)
        save_page(out_dir, "vertical_two_col", f"page_{i:02d}", img, upper + lower)


def generate_horizontal(out_dir: Path, font_path: str) -> None:
    title_font = ImageFont.truetype(font_path, 42)
    body_font = ImageFont.truetype(font_path, 29)

    pages = [
        (
            "日本語スキャン文書 OCR 評価レポート作成要領",
            [
                "作成日: 2026年12月12日 / バージョン 1.0",
                "1. 評価データセットは縦書き・横書き・混在の5分類で構成する。",
                "2. すべての計測は release ビルドでウォームアップ後に実施する。",
                "3. CER は Unicode スカラ値に基づくレーベンシュタイン距離で算出する。",
                "4. 処理時間は中央値と p95 を記録し、検出と認識の内訳を分けて示す。",
                "5. 個人情報を含む実スキャン本文は既定でレポートから除外する。",
            ],
        ),
        (
            "システム構成とモデルの整合性検証について",
            [
                "対象クレート: orono-tiny (MIT OR Apache-2.0)",
                "必須4ファイルの合計サイズは 21.96 MB であり、30 MB 未満を維持する。",
                "読み込み時に SHA-256 ダイジェストを検証し、破損ファイルを検出する。",
                "既定バックエンドは純 Rust の tract-onnx を採用し、ネイティブ依存を省く。",
                "高速化が必要な環境では任意 feature として ONNX Runtime を選択できる。",
                "テスト項目は 100% 自動実行でき、CI 上で継続的に回帰を監視する。",
            ],
        ),
    ]

    for i, (title, body) in enumerate(pages, start=1):
        img = Image.new("RGB", (PAGE_W, PAGE_H), BG_COLOR)
        draw = ImageDraw.Draw(img)
        draw.text((80, 120), title, font=title_font, fill=INK_COLOR)
        draw.line((80, 190, PAGE_W - 80, 190), fill=(120, 120, 120), width=2)
        y = 250
        for line in body:
            draw.text((80, y), line, font=body_font, fill=INK_COLOR)
            y += 95
        save_page(out_dir, "horizontal", f"page_{i:02d}", img, [title] + body)


def generate_mixed(out_dir: Path, font_path: str) -> None:
    h_title = ImageFont.truetype(font_path, 46)
    h_sub = ImageFont.truetype(font_path, 32)
    v_size = 40
    v_step = 46
    v_col_step = 90
    v_font = ImageFont.truetype(font_path, v_size)

    pages = [
        (
            ["第1章 縦横混在ページの認識", "2026年12月 技術メモ"],
            [
                "見出しが横書きで本文が縦書きの紙面は",
                "雑誌記事や報告書で頻繁に見られる形式だ。",
                "行ごとに書字方向を正しく判定できれば",
                "専用の認識器へ振り分けて精度を高められる。",
                "混在文書でも安定した抽出結果が期待できる。",
            ],
        ),
        (
            ["特集 古典籍デジタル化の現場", "記録番号: DOC-2026-08"],
            [
                "書誌情報のヘッダは英数字を含む横書きで",
                "記載され、解説本文は縦書きで組まれる。",
                "一頁の中に異なる方向が混在していても",
                "回転外接矩形の縦横比から方向を判別し",
                "それぞれの文字認識モデルで文字列を得る。",
            ],
        ),
    ]

    for i, (h_lines, v_lines) in enumerate(pages, start=1):
        img = Image.new("RGB", (PAGE_W, PAGE_H), BG_COLOR)
        draw = ImageDraw.Draw(img)
        draw.text((100, 100), h_lines[0], font=h_title, fill=INK_COLOR)
        draw.text((100, 175), h_lines[1], font=h_sub, fill=INK_COLOR)
        draw.line((100, 240, PAGE_W - 100, 240), fill=(120, 120, 120), width=2)

        start_x = PAGE_W - 190
        for col_idx, line in enumerate(v_lines):
            draw_vertical_column(img, draw, line, start_x - col_idx * v_col_step, 330, v_font, v_size, v_step)
        save_page(out_dir, "mixed", f"page_{i:02d}", img, h_lines + v_lines)


def generate_vertical_ruby(out_dir: Path, font_path: str) -> None:
    size = 44
    step_y = 50
    col_step = 112
    ruby_size = 19
    font = ImageFont.truetype(font_path, size)
    ruby_font = ImageFont.truetype(font_path, ruby_size)

    pages = [
        [
            (
                "図書館で日本語の縦書き文書を読む。",
                [(0, 3, "としょかん"), (4, 7, "にほんご"), (8, 11, "たてがき"), (11, 13, "ぶんしょ")],
            ),
            (
                "活字の印刷物には振仮名が添えられる。",
                [(0, 2, "かつじ"), (3, 6, "いんさつぶつ"), (8, 11, "ふりがな")],
            ),
            (
                "読解を助ける小さな文字の配置を確かめる。",
                [(0, 2, "どっかい"), (9, 11, "もじ"), (12, 14, "はいち")],
            ),
            (
                "本文の行と振り仮名がどう区別されるか。",
                [(0, 2, "ほんぶん"), (5, 9, "ふりがな"), (12, 14, "くべつ")],
            ),
        ],
        [
            (
                "新聞の小説欄には漢字と仮名が並ぶ。",
                [(0, 2, "しんぶん"), (3, 6, "しょうせつらん"), (8, 10, "かんじ"), (11, 13, "かな")],
            ),
            (
                "難読の語句には右側へ小さな訓を振る。",
                [(0, 2, "なんどく"), (3, 5, "ごく"), (7, 9, "みぎがわ")],
            ),
            (
                "認識器が本文を壊さず抽出できるか調べる。",
                [(0, 3, "にんしきき"), (4, 6, "ほんぶん"), (10, 12, "ちゅうしゅつ")],
            ),
            (
                "余分な誤検出の数と傾向を記録しておく。",
                [(0, 2, "よぶん"), (3, 6, "ごけんしゅつ"), (9, 11, "けいこう")],
            ),
        ],
    ]

    for i, items in enumerate(pages, start=1):
        img = Image.new("RGB", (PAGE_W, PAGE_H), BG_COLOR)
        draw = ImageDraw.Draw(img)
        start_x = PAGE_W - 220
        gt_lines = []
        ruby_records = []
        for col_idx, (text, rubies) in enumerate(items):
            draw_vertical_column(
                img,
                draw,
                text,
                start_x - col_idx * col_step,
                140,
                font,
                size,
                step_y,
                ruby_spans=rubies,
                ruby_font=ruby_font,
                ruby_size=ruby_size,
            )
            gt_lines.append(text)
            for s, e, r_txt in rubies:
                ruby_records.append({"line": col_idx, "base": text[s:e], "ruby": r_txt})

        meta = {
            "category": "vertical_ruby",
            "main_line_count": len(gt_lines),
            "ruby_span_count": len(ruby_records),
            "main_font_px": size,
            "ruby_font_px": ruby_size,
            "rubies": ruby_records,
        }
        save_page(out_dir, "vertical_ruby", f"page_{i:02d}", img, gt_lines, meta=meta)


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate synthetic Japanese OCR evaluation pages.")
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=Path("eval-local/synthetic"),
        help="Destination directory (default: eval-local/synthetic)",
    )
    parser.add_argument(
        "--font",
        type=str,
        default=None,
        help="Explicit path to a Japanese TrueType/OpenType font file",
    )
    args = parser.parse_args()

    font_path = args.font or find_japanese_font()
    if not os.path.isfile(font_path):
        print(f"error: font not found: {font_path}", file=sys.stderr)
        return 1

    out_dir: Path = args.output_dir
    out_dir.mkdir(parents=True, exist_ok=True)

    generate_vertical_single(out_dir, font_path)
    generate_vertical_two_col(out_dir, font_path)
    generate_horizontal(out_dir, font_path)
    generate_mixed(out_dir, font_path)
    generate_vertical_ruby(out_dir, font_path)

    print(f"Generated 10 synthetic pages (5 categories) in {out_dir} using font: {font_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
