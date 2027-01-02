#!/usr/bin/env python3
"""Count layout `px(N)` literals vs central `theme::layout` tokens.

Scope: `app/src` + `crates/*` except the token definitions
themselves (`crates/theme`), vendored `crates/bezel`, and
`crates/icons` (no theme dependency). Test modules, examples and
`app/src/ui_tokens.rs` (itself a token definition file) are
excluded. A literal's category comes from the builder method it
feeds (`.gap(..)` spacing, `.rounded(..)` radius, `.w(..)` width,
...); anything else is `length`.

Usage: python3 script/layout-literals.py [--json]
"""

import collections
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
LITERAL = re.compile(r"\bpx\(\s*(-?\d+(?:\.\d+)?)\s*\)")
TOKEN = re.compile(r"theme::layout::(\w+)")
METHOD = re.compile(r"\.(\w+)\(\s*$")
TESTS = re.compile(r"#\[cfg\(test\)\]\s*(pub\s+)?mod\s+tests")

CATEGORY = {}
for _m in "p px py pt pb pl pr m mx my mt mb ml mr gap gap_x gap_y top bottom left right inset".split():
    CATEGORY[_m] = "spacing"
for _m in "rounded rounded_t rounded_b rounded_l rounded_r rounded_tl rounded_tr rounded_bl rounded_br".split():
    CATEGORY[_m] = "radius"
CATEGORY.update(
    text_size="font", line_height="font",
    h="height", min_h="height", max_h="height",
    w="width", min_w="width", max_w="width", flex_basis="width",
    size="size",
    border="border", border_t="border", border_b="border",
    border_l="border", border_r="border",
)
TOKEN_CATEGORY = {
    "SPACE": "spacing", "space": "spacing", "RADIUS": "radius",
    "TEXT": "font", "HEIGHT": "height", "WIDTH": "width",
    "SIZE": "size", "BORDER": "border", "LENGTH": "length",
}


def main() -> int:
    scopes = [ROOT / "app/src"] + [
        p for p in sorted((ROOT / "crates").iterdir())
        if p.name not in ("theme", "bezel", "icons")
    ]
    literals: collections.Counter = collections.Counter()
    tokens: collections.Counter = collections.Counter()
    files = 0
    for scope in scopes:
        for path in sorted(scope.rglob("*.rs")):
            if "examples" in path.parts or "tests" in path.parts:
                continue
            if path.relative_to(ROOT).as_posix() == "app/src/ui_tokens.rs":
                continue
            text = path.read_text(errors="ignore")
            match = TESTS.search(text)
            if match:
                text = text[: match.start()]
            files += 1
            for hit in LITERAL.finditer(text):
                before = text[max(0, hit.start() - 60): hit.start()]
                method = METHOD.search(before)
                literals[CATEGORY.get(method.group(1), "length") if method else "length"] += 1
            for hit in TOKEN.finditer(text):
                prefix = hit.group(1).split("_")[0]
                if prefix in TOKEN_CATEGORY:
                    tokens[TOKEN_CATEGORY[prefix]] += 1
    categories = sorted(set(literals) | set(tokens))
    report = {
        category: {"literals": literals[category], "tokens": tokens[category]}
        for category in categories
    }
    total_lit, total_tok = sum(literals.values()), sum(tokens.values())
    if "--json" in sys.argv:
        print(json.dumps({"files": files, "categories": report,
                          "literals": total_lit, "tokens": total_tok}, indent=1))
    else:
        print(f"{'category':<10} {'literals':>9} {'tokens':>8}")
        for category in categories:
            print(f"{category:<10} {literals[category]:>9} {tokens[category]:>8}")
        migrated = total_tok / (total_tok + total_lit) * 100 if total_tok + total_lit else 0.0
        print(f"{'total':<10} {total_lit:>9} {total_tok:>8}  ({migrated:.1f}% tokenised, {files} files)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
