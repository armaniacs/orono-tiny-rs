#!/usr/bin/env python3
"""Generate long-line pages for the PBI-21 in-flight memory measurement.

Each page holds `--columns x --lines` horizontal Japanese lines of exactly
`--chars` characters, so every rectified crop falls into the same frame bucket
(at 30 px font, 7 characters and 48 px spacing the bucket is 32 frames).
Output is meant for gitignored `eval-local/`; see
`docs/eval/2026-12-12-ppocrv6-comparison.md` section 10.

Usage:
  python3 examples/eval_bench/generate_long_lines.py \
      --output-dir eval-local/long_lines/set --pages 10 \
      --lines 32 --chars 7 --font-size 30 --spacing 48
"""

from __future__ import annotations

import argparse
import os
import unicodedata
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

PAGE_W = 1200
INK = (20, 20, 20)
BG = (255, 255, 255)
TEXT = "静かな朝の図書館で古い印刷物をめくる縦書きの活字は右から左へ整然と並ぶ"


def find_font() -> str:
    dirs = ["/System/Library/Fonts", "/Library/Fonts", "/System/Library/Fonts/Supplemental"]
    for keyword in ["ヒラギノ明朝 ProN", "ヒラギノ角ゴシック W3", "YuMincho"]:
        for directory in dirs:
            if not os.path.isdir(directory):
                continue
            for entry in sorted(os.listdir(directory)):
                if keyword in unicodedata.normalize("NFC", entry):
                    candidate = os.path.join(directory, entry)
                    if os.path.isfile(candidate):
                        return candidate
    raise RuntimeError("no Japanese font found; pass --font")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output-dir", type=Path, default=Path("eval-local/long_lines/set"))
    parser.add_argument("--pages", type=int, default=10)
    parser.add_argument("--lines", type=int, default=32, help="rows per column")
    parser.add_argument("--columns", type=int, default=1)
    parser.add_argument("--chars", type=int, default=7)
    parser.add_argument("--font-size", type=int, default=30)
    parser.add_argument("--spacing", type=int, default=48)
    parser.add_argument("--font", default=None)
    args = parser.parse_args()

    font = ImageFont.truetype(args.font or find_font(), args.font_size)
    page_h = 80 + args.lines * args.spacing + 40
    out_dir: Path = args.output_dir
    out_dir.mkdir(parents=True, exist_ok=True)

    for page in range(1, args.pages + 1):
        img = Image.new("RGB", (PAGE_W, page_h), BG)
        draw = ImageDraw.Draw(img)
        gt = []
        for col in range(args.columns):
            for row in range(args.lines):
                i = col * args.lines + row
                start = (i * 3) % (len(TEXT) - args.chars)
                text = TEXT[start : start + args.chars]
                draw.text(
                    (60 + col * (PAGE_W - 120) // args.columns, 60 + row * args.spacing),
                    text,
                    font=font,
                    fill=INK,
                )
                gt.append(text)
        img.save(out_dir / f"page_{page:02d}.png")
        (out_dir / f"page_{page:02d}.txt").write_text("\n".join(gt) + "\n", encoding="utf-8")
    print(
        f"generated {args.pages} pages of {args.columns}x{args.lines} lines "
        f"in {out_dir} ({PAGE_W}x{page_h})"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
