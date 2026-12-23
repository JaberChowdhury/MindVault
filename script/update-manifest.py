#!/usr/bin/env python3
"""Generate update.json, the static update manifest.

The updater fetches this file from raw.githubusercontent.com
(main branch) instead of the GitHub API, which rate-limits
unauthenticated clients per IP. The release workflow runs this
after publishing and commits the result to main; custom update
feeds serve the same format (see docs/release.md).

Usage:
  update-manifest.py --tag v0.0.3 --dist dist \
      --notes release-notes.md --repo JaberChowdhury/MindVault \
      [--asset name:size ...] > update.json
"""
import argparse
import json
import os
import sys


def version_of(tag):
    return tag[1:] if tag[:1] in ("v", "V") else tag


def build(tag, repo, notes, assets):
    """assets: list of (name, size). Returns the manifest dict."""
    version = version_of(tag)
    base = f"https://github.com/{repo}/releases/download/{tag}"
    return {
        "schema": 1,
        "version": version,
        "tag": tag,
        "name": f"MindVault {tag}",
        "html_url": f"https://github.com/{repo}/releases/tag/{tag}",
        "draft": False,
        "prerelease": "-" in version,
        "notes": notes.strip(),
        "assets": [
            {"name": name, "url": f"{base}/{name}", "size": size}
            for name, size in sorted(assets)
        ],
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--tag", required=True)
    ap.add_argument("--repo", default="JaberChowdhury/MindVault")
    ap.add_argument("--dist", help="directory of published archives")
    ap.add_argument("--notes", help="release-notes markdown file")
    ap.add_argument("--asset", action="append", default=[],
                    help="extra asset as name:size (repeatable)")
    args = ap.parse_args(argv)

    assets = []
    if args.dist:
        for name in sorted(os.listdir(args.dist)):
            path = os.path.join(args.dist, name)
            if os.path.isfile(path):
                assets.append((name, os.path.getsize(path)))
    for spec in args.asset:
        name, _, size = spec.rpartition(":")
        assets.append((name, int(size or 0)))
    if not any(name == "SHA256SUMS" for name, _ in assets):
        assets.append(("SHA256SUMS", 0))

    notes = ""
    if args.notes and os.path.exists(args.notes):
        with open(args.notes, encoding="utf-8") as fh:
            notes = fh.read()
    json.dump(build(args.tag, args.repo, notes, assets), sys.stdout,
              indent=2, ensure_ascii=False)
    sys.stdout.write("\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
