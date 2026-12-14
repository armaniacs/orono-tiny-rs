#!/usr/bin/env python3
"""Interleaved A/B benchmark of two `eval_bench` release binaries.

Each round runs both binaries back to back (the order alternates every round so
thermal drift and background load do not systematically favour one side), wraps
every run in `/usr/bin/time` to capture peak RSS, and finally reports medians
across rounds plus an output-parity check (recognized text and line counts per
page). Raw per-run JSON is kept in `--out-dir` so numbers can be re-derived.

Example:
  python3 scripts/bench_ab.py \
    --base eval-local/tuning/bin/eval_bench_base \
    --cand eval-local/tuning/bin/eval_bench_pbi64 \
    --dataset-dir eval-local/synthetic --models-dir orono-tiny-models \
    --rounds 5 --out-dir eval-local/tuning/pbi64_synthetic \
    --output-md eval-local/tuning/pbi64_synthetic.md
"""

from __future__ import annotations

import argparse
import json
import platform
import re
import statistics
import subprocess
import sys
from pathlib import Path

RSS_PATTERNS = (
    # macOS `/usr/bin/time -l`: bytes.
    (re.compile(r"^\s*(\d+)\s+maximum resident set size", re.M), 1),
    # GNU `/usr/bin/time -v`: kilobytes.
    (re.compile(r"Maximum resident set size \(kbytes\):\s*(\d+)"), 1024),
)


def time_flag() -> str:
    return "-l" if platform.system() == "Darwin" else "-v"


def parse_peak_rss_bytes(stderr: str) -> int | None:
    for pattern, scale in RSS_PATTERNS:
        m = pattern.search(stderr)
        if m:
            return int(m.group(1)) * scale
    return None


def run_once(binary: Path, args: argparse.Namespace, json_path: Path) -> dict:
    cmd = [
        "/usr/bin/time",
        time_flag(),
        str(binary),
        "--dataset-dir",
        str(args.dataset_dir),
        "--models-dir",
        str(args.models_dir),
        "--warmup",
        str(args.warmup),
        "--runs",
        str(args.runs),
        "--include-text",
        "--output-json",
        str(json_path),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True)
    if proc.returncode != 0:
        sys.stderr.write(proc.stdout + proc.stderr)
        raise SystemExit(f"benchmark run failed: {' '.join(cmd)}")
    report = json.loads(json_path.read_text())
    return {"report": report, "peak_rss": parse_peak_rss_bytes(proc.stderr)}


def summarize(runs: list[dict]) -> dict:
    def med(values):
        values = [v for v in values if v is not None]
        return statistics.median(values) if values else None

    reports = [r["report"] for r in runs]
    return {
        "load_ms": med([r["load_ms"] for r in reports]),
        "page_median_ms": med([r["overall"]["median_ms"] for r in reports]),
        "page_p95_ms": med([r["overall"]["p95_ms"] for r in reports]),
        "detect_median_ms": med(
            [statistics.median(p["detect_ms"] for p in r["pages"]) for r in reports]
        ),
        "recognize_median_ms": med(
            [statistics.median(p["recognize_ms"] for p in r["pages"]) for r in reports]
        ),
        "peak_rss_mib": med(
            [r["peak_rss"] / (1024 * 1024) if r["peak_rss"] else None for r in runs]
        ),
        "mean_cer": reports[0]["overall"]["mean_cer"],
        "category_cer": {c["category"]: c["mean_cer"] for c in reports[0]["categories"]},
    }


def page_outputs(report: dict) -> dict:
    out = {}
    for p in report["pages"]:
        key = f"{p['category']}/{p['page_id']}"
        out[key] = (p.get("predicted_text"), p["line_count"], p["vertical_lines"], p["horizontal_lines"])
    return out


def fmt(v, digits=1):
    if v is None:
        return "n/a"
    if isinstance(v, float):
        return f"{v:.{digits}f}"
    return str(v)


def delta(base, cand):
    if base in (None, 0) or cand is None:
        return "n/a"
    return f"{(cand - base) / base * 100:+.1f}%"


def render_md(args, base, cand, parity) -> str:
    rows = [
        ("Load (ms)", "load_ms", 1),
        ("Page median (ms)", "page_median_ms", 1),
        ("Page p95 (ms)", "page_p95_ms", 1),
        ("Detect median (ms)", "detect_median_ms", 1),
        ("Recognize median (ms)", "recognize_median_ms", 1),
        ("Peak RSS (MiB)", "peak_rss_mib", 1),
        ("Mean CER", "mean_cer", 4),
    ]
    lines = [
        f"# A/B: `{args.base.name}` vs `{args.cand.name}`",
        "",
        f"- Dataset: `{args.dataset_dir}`",
        f"- Rounds: {args.rounds} (interleaved, order alternates), "
        f"warmup {args.warmup}, runs {args.runs} per page",
        f"- Host: {platform.system()} {platform.machine()}",
        "",
        "| Metric | Base | Candidate | Delta |",
        "|---|---:|---:|---:|",
    ]
    for label, key, digits in rows:
        lines.append(
            f"| {label} | {fmt(base[key], digits)} | {fmt(cand[key], digits)} "
            f"| {delta(base[key], cand[key])} |"
        )
    lines += ["", "| Category | Base CER | Candidate CER |", "|---|---:|---:|"]
    for cat in sorted(base["category_cer"]):
        lines.append(
            f"| {cat} | {base['category_cer'][cat]:.4f} "
            f"| {cand['category_cer'].get(cat, float('nan')):.4f} |"
        )
    lines += [
        "",
        f"- Output parity (text and line counts): {parity['identical']}/{parity['total']} pages identical",
    ]
    if parity["differing"]:
        lines.append(f"- Differing pages: {', '.join(parity['differing'])}")
    return "\n".join(lines) + "\n"


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", type=Path, required=True)
    ap.add_argument("--cand", type=Path, required=True)
    ap.add_argument("--dataset-dir", type=Path, required=True)
    ap.add_argument("--models-dir", type=Path, required=True)
    ap.add_argument("--rounds", type=int, default=5)
    ap.add_argument("--warmup", type=int, default=1)
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--out-dir", type=Path, required=True)
    ap.add_argument("--output-md", type=Path)
    ap.add_argument("--output-json", type=Path)
    args = ap.parse_args()

    args.out_dir.mkdir(parents=True, exist_ok=True)
    runs = {"base": [], "cand": []}
    for i in range(args.rounds):
        order = ("base", "cand") if i % 2 == 0 else ("cand", "base")
        for who in order:
            binary = args.base if who == "base" else args.cand
            result = run_once(binary, args, args.out_dir / f"{who}_{i}.json")
            runs[who].append(result)
            print(
                f"round {i} {who}: page median {result['report']['overall']['median_ms']:.1f} ms, "
                f"load {result['report']['load_ms']:.1f} ms, rss {result['peak_rss']}",
                file=sys.stderr,
            )

    base = summarize(runs["base"])
    cand = summarize(runs["cand"])
    base_out = page_outputs(runs["base"][0]["report"])
    cand_out = page_outputs(runs["cand"][0]["report"])
    differing = sorted(k for k in base_out if base_out[k] != cand_out.get(k))
    parity = {"total": len(base_out), "identical": len(base_out) - len(differing), "differing": differing}

    md = render_md(args, base, cand, parity)
    print(md)
    if args.output_md:
        args.output_md.write_text(md)
    if args.output_json:
        args.output_json.write_text(
            json.dumps({"base": base, "cand": cand, "parity": parity}, indent=2, ensure_ascii=False)
        )


if __name__ == "__main__":
    main()
