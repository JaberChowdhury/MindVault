#!/usr/bin/env python3
"""Generate a large markdown doc for PDF-export memory testing.

    script/make-large-doc.py out.md [--sections 400]

Headings, prose, tables, lists and code blocks — the shapes that
make export allocate (layout, font DB, embedded subsets). Default
is ~400 sections / several hundred pages.
"""
import argparse
import sys
from pathlib import Path

PARA = ("MindVault exports this document to PDF while CI watches the "
        "process memory before, during and after the export, then "
        "checks that releasing export memory returns the process to "
        "near its baseline instead of holding the export peak. ")


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("out", type=Path)
    ap.add_argument("--sections", type=int, default=400)
    args = ap.parse_args(argv)
    parts = ["# Large export memory test\n"]
    for i in range(args.sections):
        parts.append(f"\n## Section {i + 1}\n")
        parts.append(PARA * 6 + "\n")
        parts.append("\n| Metric | Before | Peak | After |\n| --- | --- | --- | --- |\n")
        for r in range(6):
            parts.append(f"| row {r} | {i} | {i * 2} | {i} |\n")
        parts.append("\n- alpha\n- beta\n- gamma\n\n```rust\nfn export() { /* section "
                     f"{i} */ }}\n```\n")
    args.out.write_text("".join(parts), encoding="utf-8")
    print(f"{args.out}: {args.out.stat().st_size} bytes, {args.sections} sections")
    return 0


if __name__ == "__main__":
    sys.exit(main())
