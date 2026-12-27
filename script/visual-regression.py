#!/usr/bin/env python3
"""MindVault visual regression: golden PNGs from the `shot` example.

Stdlib only (own PNG codec — no PIL in CI). Renders a fixed fixture
vault headlessly (lavapipe software Vulkan) per theme/mode and diffs
against committed goldens in script/visual-regression-goldens/.

    script/visual-regression.py generate [--out DIR] [--shot-bin PATH]
        Render every variant into DIR (default: the goldens dir).
        This is how goldens are (re)created; review the PNGs before
        committing — a golden update is a deliberate UI change.
    script/visual-regression.py check [--out DIR] [--shot-bin PATH]
        Render into DIR (default /tmp/mv-visual), diff vs goldens,
        write <variant>-diff.png + report.json/report.md there.
        Exit 0 = within tolerance, 1 = regression/missing, 2 = usage.
    script/visual-regression.py diff A.png B.png [--out diff.png]
        Diff two PNGs, print metrics as JSON.
    script/visual-regression.py selftest
        PNG codec + diff-metric unit checks (no shot binary needed).

Why tolerance instead of byte equality: the renderer is lavapipe
(Mesa software Vulkan). Mesa/lavapipe versions, fontconfig and
freetype builds differ between this VM and GitHub runners, so
anti-aliased edges and glyph rasterisation shift by a few intensity
levels run-to-run across machines even when the UI is identical.
Byte/pixel equality would flake; a perceptual budget catches real
layout/colour/text regressions while absorbing renderer variance:

  * changed_pct  — % pixels whose max channel delta exceeds 16/255
  * mean_abs     — mean absolute per-channel delta (0..255)
  * ahash        — 16x16 average-hash Hamming distance (0..256)

Defaults: changed_pct <= 2.5, mean_abs <= 3.0, ahash <= 24. A theme
swap (dark vs light) scores changed_pct ~90+, mean_abs ~100+; a
moved/removed panel scores well above the changed budget. Tighten
via --max-changed-pct/--max-mean-abs/--max-ahash when the renderer
is pinned (same machine); CI keeps the defaults (see
.github/workflows/visual-regression.yml).

Determinism measures: fixed fixture vault (fixed contents + mtimes),
throwaway HOME with only vault_path seeded, TZ=UTC, LANG=C.UTF-8,
fixed window size and settle time, inherited SHOT_* stripped, and
goldens re-encoded through this script's PNG writer so encoder
metadata (tIME etc.) never enters the comparison.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import struct
import subprocess
import sys
import time
import zlib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
GOLDENS = REPO / "script" / "visual-regression-goldens"
WINDOW = (1280, 800)
SETTLE_MS = "1500"
FIXTURE_MTIME = 1767225600  # 2026-01-01T00:00:00Z, fixed for all files

# name -> extra shot env. Theme names are exact SHOT_THEME values
# (app/src/themes.rs); glass variants pin the opacity slider so the
# golden does not depend on persisted settings.
VARIANTS = {
    "main-dark": {"SHOT_THEME": "MindVault Default Dark"},
    "main-light": {"SHOT_THEME": "MindVault Default Light"},
    "main-dark-glass": {"SHOT_THEME": "MindVault Default Dark Glass",
                        "SHOT_GLASS_OPACITY": "65"},
    "main-light-glass": {"SHOT_THEME": "MindVault Default Light Glass",
                         "SHOT_GLASS_OPACITY": "65"},
    "palette-dark": {"SHOT_THEME": "MindVault Default Dark", "SHOT_PALETTE": "1"},
    "search-dark": {"SHOT_THEME": "MindVault Default Dark",
                    "SHOT_SEARCH": "quixotic"},
}

FIXTURE = {
    "Welcome.md": """\
---
tags: [home, guide]
aliases: [Start Here]
---

# Welcome to MindVault

A **deterministic** fixture vault for visual regression. It links to
[[Alpha]] and [[Beta]], carries #guide tags, and exercises the
editor surfaces that must not drift silently.

> [!tip] Golden rule
> If this frame changes, the diff image says where.

- [x] Render the shell headlessly
- [ ] Compare against the golden
- [ ] Ship it

| Surface | Mode |
|---|---|
| Editor | live preview |
| Search | quixotic zephyr |

```rust
fn main() { println!("mindvault"); }
```
""",
    "Projects/Alpha.md": """\
---
tags: [project, area/work]
status: active
---

# Alpha

The alpha project note. Back to [[Welcome]]; see also [[Beta]].
Searchable phrase: quixotic zephyr.
""",
    "Projects/Beta.md": """\
---
tags: [project]
status: paused
---

# Beta

Beta notes with a [[Welcome]] backlink and #project tag.
""",
    "Daily/2026-01-01.md": """\
# 2026-01-01

Daily note fixture. Linked from [[Welcome]].
""",
    "Reference.md": """\
# Reference

Plain reference note so the explorer tree has depth and breadth.
""",
}


# ----------------------------------------------------------------------
# PNG codec (8-bit, non-interlaced; colour types 0/2/3/4/6 on decode,
# RGBA on encode). Enough for shot output; anything else errors loudly
# rather than diffing garbage.
# ----------------------------------------------------------------------

def _chunk(kind: bytes, data: bytes) -> bytes:
    return (struct.pack(">I", len(data)) + kind + data
            + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF))


def encode_png(width: int, height: int, rgba: bytes) -> bytes:
    """RGBA8 -> PNG bytes. Filter 0 (None) on every row: for flat UI
    frames zlib alone compresses as well as filtered rows (measured
    97 KiB vs 115 KiB on a 2560x1600 main-dark frame), encoding is
    ~100x faster in pure Python, and goldens decode via the fast
    path below. No ancillary chunks: no tIME/metadata, ever."""
    stride = width * 4
    raw = b"".join(b"\x00" + rgba[y * stride:(y + 1) * stride]
                   for y in range(height))
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + _chunk(b"IHDR", ihdr)
            + _chunk(b"IDAT", zlib.compress(raw, 9))
            + _chunk(b"IEND", b""))


def decode_png(data: bytes) -> tuple[int, int, bytes]:
    """PNG bytes -> (width, height, RGBA8 bytes)."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG")
    pos, idat, palette, trns = 8, bytearray(), None, None
    width = height = bit_depth = colour = interlace = None
    while pos < len(data):
        (length,) = struct.unpack(">I", data[pos:pos + 4])
        kind = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + length]
        if kind == b"IHDR":
            (width, height, bit_depth, colour, _comp, _filt,
             interlace) = struct.unpack(">IIBBBBB", body)
        elif kind == b"PLTE":
            palette = body
        elif kind == b"tRNS":
            trns = body
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
        pos += 12 + length
    if bit_depth != 8 or interlace != 0:
        raise ValueError(f"unsupported PNG: bit_depth={bit_depth} "
                         f"interlace={interlace} (want 8-bit, none)")
    channels = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}.get(colour)
    if channels is None:
        raise ValueError(f"unsupported PNG colour type {colour}")
    raw = zlib.decompress(bytes(idat))
    stride = width * channels
    if colour == 6 and all(raw[y * (stride + 1)] == 0
                           for y in range(height)):
        # Fast path (goldens written by encode_png): strip the
        # per-row filter bytes, no per-byte reconstruction.
        return width, height, b"".join(
            raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)]
            for y in range(height))
    out = bytearray(width * height * 4)
    prev = bytearray(stride)
    src = 0
    for y in range(height):
        ftype = raw[src]
        src += 1
        row = bytearray(raw[src:src + stride])
        src += stride
        for i in range(stride):
            left = row[i - channels] if i >= channels else 0
            up = prev[i]
            up_left = prev[i - channels] if i >= channels else 0
            if ftype == 1:
                pred = left
            elif ftype == 2:
                pred = up
            elif ftype == 3:
                pred = (left + up) // 2
            elif ftype == 4:
                p = left + up - up_left
                pa, pb, pc = abs(p - left), abs(p - up), abs(p - up_left)
                pred = left if (pa <= pb and pa <= pc) else (
                    up if pb <= pc else up_left)
            elif ftype == 0:
                pred = 0
            else:
                raise ValueError(f"bad PNG filter {ftype}")
            row[i] = (row[i] + pred) & 0xFF
        prev = row
        dst = y * width * 4
        for x in range(width):
            s = x * channels
            if colour == 6:
                out[dst:dst + 4] = row[s:s + 4]
            elif colour == 2:
                out[dst:dst + 3] = row[s:s + 3]
                out[dst + 3] = 255
            elif colour == 0:
                g = row[s]
                out[dst:dst + 4] = bytes((g, g, g, 255))
            elif colour == 4:
                g = row[s]
                out[dst:dst + 4] = bytes((g, g, g, row[s + 1]))
            else:  # palette
                idx = row[s]
                out[dst:dst + 3] = palette[idx * 3:idx * 3 + 3]
                out[dst + 3] = trns[idx] if trns and idx < len(trns) else 255
            dst += 4
    return width, height, bytes(out)


# ----------------------------------------------------------------------
# Diff metrics
# ----------------------------------------------------------------------

def ahash(width: int, height: int, rgba: bytes, cells: int = 16) -> list[int]:
    """Average hash: cells x cells block-mean luminance vs global mean."""
    means = []
    for cy in range(cells):
        y0, y1 = cy * height // cells, max(cy * height // cells + 1,
                                           (cy + 1) * height // cells)
        for cx in range(cells):
            x0, x1 = cx * width // cells, max(cx * width // cells + 1,
                                              (cx + 1) * width // cells)
            total = count = 0
            for y in range(y0, y1, 4):
                base = y * width * 4
                for x in range(x0, x1, 4):
                    i = base + x * 4
                    total += (rgba[i] * 299 + rgba[i + 1] * 587
                              + rgba[i + 2] * 114) // 1000
                    count += 1
            means.append(total / count)
    avg = sum(means) / len(means)
    return [1 if m >= avg else 0 for m in means]


def diff_metrics(a: tuple[int, int, bytes],
                 b: tuple[int, int, bytes]) -> dict:
    (wa, ha, pa), (wb, hb, pb) = a, b
    if (wa, ha) != (wb, hb):
        return dict(same_size=False, size_a=[wa, ha], size_b=[wb, hb],
                    changed_pct=100.0, mean_abs=255.0, ahash_hamming=256)
    pixels = wa * ha
    if pa == pb:
        return dict(same_size=True, size=[wa, ha], changed_pct=0.0,
                    changed_pixels=0, pixels=pixels, mean_abs=0.0,
                    max_delta=0, ahash_hamming=0)
    changed = 0
    total_abs = 0
    max_delta = 0
    for i in range(0, len(pa), 4):
        d = max(abs(pa[i] - pb[i]), abs(pa[i + 1] - pb[i + 1]),
                abs(pa[i + 2] - pb[i + 2]), abs(pa[i + 3] - pb[i + 3]))
        if d > 16:
            changed += 1
        if d > max_delta:
            max_delta = d
        total_abs += (abs(pa[i] - pb[i]) + abs(pa[i + 1] - pb[i + 1])
                      + abs(pa[i + 2] - pb[i + 2]))
    ha_bits, hb_bits = ahash(wa, ha, pa), ahash(wb, hb, pb)
    return dict(
        same_size=True, size=[wa, ha],
        changed_pct=round(100.0 * changed / pixels, 4),
        changed_pixels=changed, pixels=pixels,
        mean_abs=round(total_abs / (pixels * 3), 4),
        max_delta=max_delta,
        ahash_hamming=sum(x != y for x, y in zip(ha_bits, hb_bits)),
    )


def diff_image(a: tuple[int, int, bytes],
               b: tuple[int, int, bytes]) -> bytes:
    """Dimmed golden with changed pixels painted red (magenta where
    the delta is large), encoded PNG. Same-size inputs only."""
    (w, h, pa), (_, _, pb) = a, b
    out = bytearray(len(pa))
    for i in range(0, len(pa), 4):
        d = max(abs(pa[i] - pb[i]), abs(pa[i + 1] - pb[i + 1]),
                abs(pa[i + 2] - pb[i + 2]))
        if d > 64:
            out[i:i + 4] = b"\xff\x00\xff\xff"
        elif d > 16:
            out[i:i + 4] = b"\xff\x30\x30\xff"
        else:
            g = (pa[i] + pa[i + 1] + pa[i + 2]) // 6
            out[i:i + 4] = bytes((g, g, g, 255))
    return encode_png(w, h, bytes(out))


# ----------------------------------------------------------------------
# Rendering
# ----------------------------------------------------------------------

def fixture_hash() -> str:
    h = hashlib.sha256()
    for name in sorted(FIXTURE):
        h.update(name.encode())
        h.update(FIXTURE[name].encode())
    h.update(json.dumps(VARIANTS, sort_keys=True).encode())
    h.update(f"{WINDOW}x{SETTLE_MS}".encode())
    h.update(b"active=Welcome.md tabs=Welcome,Alpha expanded=Daily,Projects")
    return h.hexdigest()


def write_fixture(root: Path) -> tuple[Path, Path]:
    """Create fixture vault + throwaway HOME under root."""
    vault = root / "visual-vault"
    home = root / "home"
    for rel, text in FIXTURE.items():
        path = vault / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    cfg = home / ".config" / "mindvault"
    cfg.mkdir(parents=True, exist_ok=True)
    (cfg / "state.json").write_text(json.dumps({"vault_path": str(vault)}))
    # Vault-scoped state: open the rich Welcome note (not whatever the
    # explorer sorts first) with folders expanded, so the golden
    # exercises editor callouts/tasks/table/code + a real tree.
    mv = vault / ".mindvault"
    mv.mkdir(parents=True, exist_ok=True)
    (mv / "state.json").write_text(json.dumps({
        "active_note": "Welcome.md",
        "open_tabs": ["Welcome.md", "Projects/Alpha.md"],
        "expanded": ["Daily", "Projects"],
    }))
    for path in sorted(vault.rglob("*")):
        os.utime(path, (FIXTURE_MTIME, FIXTURE_MTIME))
    return vault, home


def find_shot_bin(explicit: str | None) -> Path | None:
    candidates = []
    if explicit:
        candidates.append(Path(explicit))
    if os.environ.get("MV_SHOT_BIN"):
        candidates.append(Path(os.environ["MV_SHOT_BIN"]))
    if os.environ.get("CARGO_TARGET_DIR"):
        candidates.append(Path(os.environ["CARGO_TARGET_DIR"])
                          / "debug/examples/shot")
    candidates += [REPO / "target/debug/examples/shot",
                   REPO / "target/release/examples/shot"]
    for cand in candidates:
        if cand.is_file() and os.access(cand, os.X_OK):
            return cand
    return None


def render(shot: Path, out_dir: Path, only: list[str] | None,
           work_root: Path) -> dict[str, Path]:
    """Render variants into out_dir as re-encoded (metadata-free) PNGs."""
    vault, home = write_fixture(work_root)
    out_dir.mkdir(parents=True, exist_ok=True)
    rendered = {}
    names = only or list(VARIANTS)
    for name in names:
        env = {k: v for k, v in os.environ.items()
               if not k.startswith("SHOT_")}
        env.update({
            "HOME": str(home), "TZ": "UTC", "LANG": "C.UTF-8",
            "LC_ALL": "C.UTF-8",
            "SHOT_WIDTH": str(WINDOW[0]), "SHOT_HEIGHT": str(WINDOW[1]),
            "SHOT_SETTLE_MS": SETTLE_MS,
        })
        icd = Path("/usr/share/vulkan/icd.d/lvp_icd.json")
        if icd.is_file():
            env["VK_ICD_FILENAMES"] = str(icd)
        env.update(VARIANTS[name])
        raw_png = work_root / f"{name}-raw.png"
        t0 = time.perf_counter()
        proc = subprocess.run([str(shot), str(raw_png)], env=env,
                              capture_output=True, text=True, timeout=300)
        wall = time.perf_counter() - t0
        if proc.returncode != 0 or not raw_png.is_file():
            raise RuntimeError(
                f"shot {name} failed rc={proc.returncode}\n"
                f"stdout: {proc.stdout[-500:]}\nstderr: {proc.stderr[-500:]}")
        width, height, rgba = decode_png(raw_png.read_bytes())
        # Headless renderer scale factor is 2 (1280x800 logical ->
        # 2560x1600 PNG); accept 1x too so a scale change is a
        # golden-regeneration event, not a harness crash. The
        # golden's own dimensions define the expected size in check.
        if (width, height) not in (WINDOW, (WINDOW[0] * 2, WINDOW[1] * 2)):
            raise RuntimeError(f"shot {name}: got {width}x{height}, "
                               f"want {WINDOW} logical (1x or 2x)")
        dest = out_dir / f"{name}.png"
        dest.write_bytes(encode_png(width, height, rgba))
        rendered[name] = dest
        print(f"  {name}: {wall:.1f}s -> {dest} "
              f"({dest.stat().st_size // 1024} KiB)")
    return rendered


def write_manifest(out_dir: Path, rendered: dict[str, Path]) -> None:
    manifest = {
        "fixture_hash": fixture_hash(),
        "window": list(WINDOW),
        "settle_ms": int(SETTLE_MS),
        "renderer": "headless shot example, lavapipe software Vulkan "
                    "(VK_ICD_FILENAMES=lvp_icd.json when present)",
        "variants": {name: {"env": VARIANTS[name],
                            "sha256": hashlib.sha256(
                                path.read_bytes()).hexdigest(),
                            "bytes": path.stat().st_size}
                     for name, path in sorted(rendered.items())},
        "note": "Regenerate with script/visual-regression.py generate; "
                "review PNGs before committing. Cross-machine "
                "lavapipe/font variance is absorbed by the diff "
                "tolerance, not by byte equality.",
    }
    (out_dir / "manifest.json").write_text(
        json.dumps(manifest, indent=2) + "\n")


# ----------------------------------------------------------------------
# Commands
# ----------------------------------------------------------------------

def cmd_generate(args) -> int:
    shot = find_shot_bin(args.shot_bin)
    if shot is None:
        print("shot binary not found (build: cargo build -p "
              "markdown-editor --example shot; or --shot-bin PATH)",
              file=sys.stderr)
        return 2
    out = Path(args.out) if args.out else GOLDENS
    work = Path(args.work)
    print(f"generating goldens with {shot} -> {out}")
    rendered = render(shot, out, args.only, work)
    # Manifest covers every golden present, not only this run's subset.
    present = {name: out / f"{name}.png" for name in VARIANTS
               if (out / f"{name}.png").is_file()}
    write_manifest(out, present)
    print(f"wrote {len(rendered)} PNG(s) + manifest.json "
          f"(fixture {fixture_hash()[:12]})")
    return 0


def cmd_check(args) -> int:
    shot = find_shot_bin(args.shot_bin)
    if shot is None:
        print("shot binary not found (build: cargo build -p "
              "markdown-editor --example shot; or --shot-bin PATH)",
              file=sys.stderr)
        return 2
    goldens = Path(args.goldens) if args.goldens else GOLDENS
    out = Path(args.out)
    rendered = render(shot, out / "actual", args.only, Path(args.work))
    results, failures = {}, []
    for name, actual_path in rendered.items():
        golden_path = goldens / f"{name}.png"
        if not golden_path.is_file():
            results[name] = dict(pass_=False, error="golden missing")
            failures.append(name)
            continue
        golden = decode_png(golden_path.read_bytes())
        actual = decode_png(actual_path.read_bytes())
        metrics = diff_metrics(golden, actual)
        ok = (metrics["same_size"]
              and metrics["changed_pct"] <= args.max_changed_pct
              and metrics["mean_abs"] <= args.max_mean_abs
              and metrics["ahash_hamming"] <= args.max_ahash)
        metrics["pass_"] = ok
        results[name] = metrics
        if metrics["same_size"]:
            (out / f"{name}-diff.png").write_bytes(
                diff_image(golden, actual))
        if not ok:
            failures.append(name)
        print(f"  {name}: {'PASS' if ok else 'FAIL'} "
              f"changed={metrics['changed_pct']}% "
              f"mean_abs={metrics['mean_abs']} "
              f"ahash={metrics['ahash_hamming']}/256")
    report = dict(fixture_hash=fixture_hash(),
                  tolerance=dict(max_changed_pct=args.max_changed_pct,
                                 max_mean_abs=args.max_mean_abs,
                                 max_ahash=args.max_ahash),
                  results=results, passed=not failures)
    out.mkdir(parents=True, exist_ok=True)
    (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    lines = ["# Visual regression", "",
             f"Fixture `{fixture_hash()[:12]}`, tolerance: changed "
             f"<= {args.max_changed_pct}%, mean_abs <= {args.max_mean_abs}, "
             f"ahash <= {args.max_ahash}/256 (lavapipe/font variance "
             "budget — see script/visual-regression.py).", "",
             "| variant | result | changed % | mean_abs | ahash |",
             "|---|---|---|---|---|"]
    for name in sorted(results):
        r = results[name]
        lines.append(f"| {name} | {'PASS' if r['pass_'] else 'FAIL'} | "
                     f"{r.get('changed_pct', '—')} | "
                     f"{r.get('mean_abs', '—')} | "
                     f"{r.get('ahash_hamming', '—')} |")
    (out / "report.md").write_text("\n".join(lines) + "\n")
    print(f"{'PASS' if not failures else 'FAIL'}: "
          f"{len(results) - len(failures)}/{len(results)} variants "
          f"within tolerance; report in {out}")
    return 0 if not failures else 1


def cmd_diff(args) -> int:
    a = decode_png(Path(args.a).read_bytes())
    b = decode_png(Path(args.b).read_bytes())
    metrics = diff_metrics(a, b)
    if args.out and metrics["same_size"]:
        Path(args.out).write_bytes(diff_image(a, b))
    print(json.dumps(metrics, indent=2))
    ok = (metrics["same_size"]
          and metrics["changed_pct"] <= args.max_changed_pct
          and metrics["mean_abs"] <= args.max_mean_abs
          and metrics["ahash_hamming"] <= args.max_ahash)
    return 0 if ok else 1


def cmd_selftest(_args) -> int:
    # Codec round-trip on a gradient + noise pattern.
    w, h = 37, 23
    rgba = bytearray()
    for y in range(h):
        for x in range(w):
            rgba += bytes(((x * 7) % 256, (y * 11) % 256,
                           ((x ^ y) * 13) % 256, 255))
    decoded = decode_png(encode_png(w, h, bytes(rgba)))
    assert decoded == (w, h, bytes(rgba)), "PNG round-trip mismatch"
    # Identical images: zero metrics.
    same = diff_metrics(decoded, decoded)
    assert same["changed_pct"] == 0 and same["mean_abs"] == 0 \
        and same["ahash_hamming"] == 0, same
    # Inverted image: everything changed, large mean.
    inv = (w, h, bytes(255 - c if i % 4 != 3 else 255
                       for i, c in enumerate(rgba)))
    far = diff_metrics(decoded, inv)
    assert far["changed_pct"] > 90 and far["mean_abs"] > 50, far
    # Small shift (<=16) is inside the per-pixel noise floor.
    shifted = (w, h, bytes(min(255, c + 8) if i % 4 != 3 else 255
                           for i, c in enumerate(rgba)))
    near = diff_metrics(decoded, shifted)
    assert near["changed_pct"] == 0 and near["mean_abs"] <= 8, near
    # Size mismatch fails closed.
    assert not diff_metrics(decoded, (w + 1, h, bytes((w + 1) * h * 4)))[
        "same_size"]
    print("selftest PASS (codec round-trip, identical/inverted/"
          "shifted/size-mismatch metrics)")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="command", required=True)

    def common(p):
        p.add_argument("--shot-bin", help="path to shot example binary")
        p.add_argument("--only", nargs="+", choices=list(VARIANTS),
                       help="subset of variants")
        p.add_argument("--work", default="/tmp/mv-visual/work",
                       help="fixture/HOME scratch dir")

    def tolerance(p):
        p.add_argument("--max-changed-pct", type=float, default=2.5)
        p.add_argument("--max-mean-abs", type=float, default=3.0)
        p.add_argument("--max-ahash", type=int, default=24)

    gen = sub.add_parser("generate", help="(re)create goldens")
    common(gen)
    gen.add_argument("--out", help="goldens dir (default: committed dir)")
    gen.set_defaults(fn=cmd_generate)

    chk = sub.add_parser("check", help="render + diff vs goldens")
    common(chk)
    tolerance(chk)
    chk.add_argument("--goldens", help="goldens dir")
    chk.add_argument("--out", default="/tmp/mv-visual/out",
                     help="actual/diff/report output dir")
    chk.set_defaults(fn=cmd_check)

    dif = sub.add_parser("diff", help="diff two PNG files")
    tolerance(dif)
    dif.add_argument("a")
    dif.add_argument("b")
    dif.add_argument("--out", help="write diff PNG here")
    dif.set_defaults(fn=cmd_diff)

    tst = sub.add_parser("selftest", help="codec/metric unit checks")
    tst.set_defaults(fn=cmd_selftest)

    args = ap.parse_args(argv)
    return args.fn(args)


if __name__ == "__main__":
    sys.exit(main())
