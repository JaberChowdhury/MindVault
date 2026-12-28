#!/usr/bin/env python3
"""Visual QA for screenshots (Windows smoke artifact): dimensions and
non-blank checks, stdlib only (reuses visual-regression.py's PNG codec).

    script/visual-qa.py shot.png [more.png ...]
        [--min-width 800] [--min-height 600]
        [--min-unique-colors 64] [--min-stddev 8] [--max-dominant-pct 98]

A blank/black/white frame (crashed renderer, window never painted,
locked desktop) has ~1 unique colour, ~0 stddev and one dominant
colour near 100%; a real MindVault window is orders of magnitude
past every threshold. Exit 0 = all pass, 1 = a check failed,
2 = usage/unreadable. Prints one JSON object per file.
"""
import argparse
import importlib.util
import json
import math
import sys
from collections import Counter
from pathlib import Path

_spec = importlib.util.spec_from_file_location(
    "visual_regression", Path(__file__).with_name("visual-regression.py"))
_vr = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_vr)
decode_png = _vr.decode_png


def analyse(path: Path) -> dict:
    width, height, rgba = decode_png(path.read_bytes())
    # Sample every 4th pixel: plenty for blank detection, fast on 4K.
    colours = Counter()
    total = 0
    mean = 0.0
    m2 = 0.0
    for i in range(0, len(rgba) - 3, 16):
        r, g, b = rgba[i], rgba[i + 1], rgba[i + 2]
        colours[(r, g, b)] += 1
        lum = 0.2126 * r + 0.7152 * g + 0.0722 * b
        total += 1
        delta = lum - mean
        mean += delta / total
        m2 += delta * (lum - mean)
    dominant = max(colours.values()) / total * 100 if total else 100.0
    return {
        "file": str(path),
        "width": width,
        "height": height,
        "unique_colors_sampled": len(colours),
        "luminance_stddev": round(math.sqrt(m2 / total), 2) if total else 0.0,
        "dominant_color_pct": round(dominant, 2),
    }


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("pngs", nargs="+", type=Path)
    ap.add_argument("--min-width", type=int, default=800)
    ap.add_argument("--min-height", type=int, default=600)
    ap.add_argument("--min-unique-colors", type=int, default=64)
    ap.add_argument("--min-stddev", type=float, default=8.0)
    ap.add_argument("--max-dominant-pct", type=float, default=98.0)
    args = ap.parse_args(argv)

    failed = False
    for path in args.pngs:
        try:
            stats = analyse(path)
        except Exception as exc:  # unreadable / unsupported PNG
            print(json.dumps({"file": str(path), "error": str(exc)}))
            failed = True
            continue
        problems = []
        if stats["width"] < args.min_width or stats["height"] < args.min_height:
            problems.append(
                f"dimensions {stats['width']}x{stats['height']} < "
                f"{args.min_width}x{args.min_height}")
        if stats["unique_colors_sampled"] < args.min_unique_colors:
            problems.append(
                f"unique colours {stats['unique_colors_sampled']} < "
                f"{args.min_unique_colors} (blank?)")
        if stats["luminance_stddev"] < args.min_stddev:
            problems.append(
                f"luminance stddev {stats['luminance_stddev']} < {args.min_stddev} (blank?)")
        if stats["dominant_color_pct"] > args.max_dominant_pct:
            problems.append(
                f"dominant colour {stats['dominant_color_pct']}% > "
                f"{args.max_dominant_pct}% (blank?)")
        stats["ok"] = not problems
        if problems:
            stats["problems"] = problems
            failed = True
        print(json.dumps(stats))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
