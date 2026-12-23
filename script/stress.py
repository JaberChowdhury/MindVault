#!/usr/bin/env python3
"""MindVault stress harness (Wave 6.5): seeded vault generator + runner.

Stdlib only. See context/stress-report.md for the level/budget rationale
(plan: ~/workspace/notes/mindvault-stress-wave.md).

    script/stress.py gen    --level L1 [--force] [--git]
    script/stress.py run    --level L1 [--quick] [--out DIR] [--shots DIR]
                            [--no-shot] [--no-leak] [--bin-dir DIR] [--idle]
    script/stress.py perf   [--level L2] [--quick] [--out DIR]
                            [--shots DIR] [--bin-dir DIR]
                            # 10k-note perf budgets: startup/index/search/
                            # graph/RSS/idle-CPU/footprint table (Wave 13)
    script/stress.py footprint [--level L2] [--quick] [--profile release]
                            [--label VM|laptop] [--vk-icd system|PATH]
                            # release-footprint record (Wave 15): shipped
                            # binary sizes (+gzip), cold CLI start, 10k
                            # open/search/graph, idle RSS/CPU, with host/
                            # profile/renderer labels + honesty warnings.
                            # Writes footprint.json/.md for `compare`.
    script/stress.py compare --template     # Obsidian-side JSON to fill in
    script/stress.py compare --mindvault footprint.json \
                             --obsidian obsidian.json [--out DIR]
                            # same-vault/same-machine comparison table;
                            # refuses mismatched vault hash/notes/host.
                            # Protocol: docs/obsidian-comparison.md
    script/stress.py report --out DIR        # combine *.json in DIR

Levels (deterministic, seeded; cached under /tmp/mv-stress/<level>/
with manifest.json + content hash; a cache hit is verified by file
count + total bytes, `--verify` rehashes everything):

    L0  100 notes, small, 5 attachments                    (baseline)
    L1  2k notes, 200 attachments, tags/daily/templates    (power user)
    L2  10k notes (5k with Bases properties), 1MB note, 100x20 table,
        500-wikilink note, canvas 500 cards, kanban 1k cards, .base
    L3  50k notes, 5MB/50k-line note, 20-deep nesting, optional git repo
    L4  hostile fixtures: corrupt frontmatter/state, read-only files,
        symlink loop, huge sparse binary, unicode/RTL/emoji names,
        invalid UTF-8, BOM/CRLF, empty and pathological notes

The runner measures, with a watchdog timeout per step (hang = fail,
process group killed):

  * generation / cache-hit time, vault size
  * CLI (`mindvault` bin): stats (= vault scan+index build, since every
    CLI invocation rebuilds the index), list, tags, backlinks, and
    search p50/p95 over repeated cold invocations. A derived
    "query-only" estimate (search median - stats median) is reported
    because cold CLI search includes process start + index build,
    unlike in-app search which reuses the live index.
  * GUI `shot` example (headless, lavapipe): wall time + peak RSS
    (VmHWM polled from /proc, or /usr/bin/time -v when present) for
    main/search/graph (and canvas/kanban/base at L2) views, with
    SHOT_TABS seeded per level and the stats overlay on.
  * `leak_check` example: RSS slope across open/close rounds.
  * data loss: vault content hash (excluding .mindvault/) before vs
    after the run must be identical.

Output: <out>/<level>.json + <out>/<level>.md with budget pass/fail.
Exit code: 0 = all budgets pass, 1 = a budget/step failed, 2 = usage.
"""

from __future__ import annotations

import argparse
import datetime
import gzip
import hashlib
import json
import os
import random
import re
import shutil
import signal
import stat
import struct
import subprocess
import sys
import time
import zlib
from pathlib import Path

GENERATOR_VERSION = 1
DEFAULT_CACHE = Path("/tmp/mv-stress")
REPO = Path(__file__).resolve().parent.parent

WORDS = (
    "vault note graph search index editor canvas kanban daily template tag "
    "link backlink property frontmatter markdown obsidian mindvault rust gpui "
    "render scroll paint frame buffer cursor selection fold outline heading "
    "table embed attachment image pdf export sync watcher snapshot recovery "
    "atomic save autosave conflict merge diff history commit branch plugin"
).split()
TAGS = ["project", "area/work", "area/home", "idea", "reference", "todo",
        "meeting", "book", "research", "archive"]

LEVELS = {
    "L0": dict(notes=100, attachments=5, tabs=5, folders=5, seed=1000),
    "L1": dict(notes=2000, attachments=200, tabs=20, folders=40, seed=1001),
    "L2": dict(notes=10000, attachments=200, tabs=60, folders=100, seed=1002),
    "L3": dict(notes=50000, attachments=200, tabs=100, folders=250, seed=1003),
    "L4": dict(notes=60, attachments=3, tabs=5, folders=4, seed=1004),
}

# Initial budgets (plan: tune from L0/L1 data). Times are wall seconds
# for the *cold CLI* / headless-shot paths on a dev build, not the
# in-app interactive budgets (keystroke <16ms etc. need a compositor).
BUDGETS = {
    # Cold-CLI search includes index + BM25 engine build (tokenising
    # every body) per invocation; the plan's <100ms p95 is the in-app
    # warm search, not measurable headless. These are regression guards.
    #          gen_s  index_s search_p95_s shot_s shot_rss_mib leak_slope
    "L0": dict(gen=30, index=2.0, search_p95=1.0, shot=60, rss=400, slope=20),
    "L1": dict(gen=60, index=3.0, search_p95=5.0, shot=90, rss=400, slope=20),
    "L2": dict(gen=180, index=8.0, search_p95=15.0, shot=180, rss=900, slope=30),
    "L3": dict(gen=600, index=30.0, search_p95=45.0, shot=300, rss=1600, slope=30),
    "L4": dict(gen=60, index=5.0, search_p95=2.0, shot=90, rss=600, slope=20),
}
# Wave 13 perf budgets for `perf` (default L2 = 10k notes). Same cold-CLI /
# headless-shot paths as BUDGETS, plus process startup, graph shot, idle CPU
# and footprint. Dev-build regression guards, not release marketing numbers;
# published numbers live in docs/benchmarks.md with host/profile labels.
PERF_BUDGETS = dict(startup_s=1.0, graph_shot_s=180, graph_rss_mib=900,
                    idle_cpu_pct=5.0, cli_rss_mib=256)
TIMEOUTS = {  # watchdog per step, seconds
    "cli": {"L0": 30, "L1": 60, "L2": 120, "L3": 300, "L4": 60},
    "shot": {"L0": 120, "L1": 180, "L2": 300, "L3": 600, "L4": 180},
    "leak": 300,
}


# --------------------------------------------------------------------------
# generation
# --------------------------------------------------------------------------

def note_text(rng: random.Random, i: int, total: int, folders: int,
              big_props: bool = False) -> str:
    folder_tag = TAGS[i % len(TAGS)]
    lines = ["---", f"tags: [{folder_tag}, stress]",
             f"created: 2026-{(i % 12) + 1:02d}-{(i % 28) + 1:02d}"]
    if big_props:  # Bases rows: typed properties to filter/sort/group on
        lines += [f"status: {['open', 'doing', 'done'][i % 3]}",
                  f"rating: {i % 10}", f"pages: {(i * 37) % 900 + 10}",
                  f"author: Author {i % 250}", "done: " + ("true" if i % 3 == 2 else "false")]
    lines += ["---", f"# Note {i:05d}", ""]
    # deterministic hub links so backlinks/search have known answers
    lines.append(f"Hub: [[Note 00000]] and neighbour [[Note {(i + 1) % total:05d}]].")
    lines.append(f"Tagged #{folder_tag} and #stress/level.")
    if i % 97 == 0:
        lines.append("The quixotic zephyr needle phrase lives here.")
    for p in range(2 + (i % 4)):
        lines.append("")
        lines.append(" ".join(rng.choices(WORDS, k=40)) + f" paragraph {p} of note {i}.")
    if i % 10 == 0:
        lines += ["", "- [ ] follow up on this", "- [x] already done"]
    if i % 25 == 0:
        lines += ["", "| col a | col b |", "|---|---|", "| 1 | 2 |", "| 3 | 4 |"]
    return "\n".join(lines) + "\n"


def png_bytes(rng: random.Random, w: int = 16, h: int = 16) -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return (struct.pack(">I", len(data)) + kind + data
                + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF))
    raw = b"".join(b"\x00" + bytes(rng.randrange(256) for _ in range(w * 3))
                   for _ in range(h))
    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw))
            + chunk(b"IEND", b""))


def write(path: Path, data) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    if isinstance(data, bytes):
        path.write_bytes(data)
    else:
        path.write_text(data, encoding="utf-8")


def gen_vault(level: str, vault: Path, git: bool) -> dict:
    spec = LEVELS[level]
    rng = random.Random(spec["seed"])
    total, folders = spec["notes"], spec["folders"]
    extras: list[str] = []

    def note_path(i: int) -> Path:
        return vault / f"folder-{i % folders:03d}" / f"Note {i:05d}.md"

    for i in range(total):
        write(note_path(i),
              note_text(rng, i, total, folders, big_props=(level == "L2" and i < 5000)))
    for a in range(spec["attachments"]):
        kind = a % 4
        if kind == 0:
            write(vault / "attachments" / f"img-{a:04d}.png", png_bytes(rng))
        elif kind == 1:
            write(vault / "attachments" / f"blob-{a:04d}.bin", rng.randbytes(4096))
        elif kind == 2:
            write(vault / "attachments" / f"doc-{a:04d}.txt",
                  ("attachment text " * 200) + f" {a}\n")
        else:
            write(vault / "attachments" / f"sheet-{a:04d}.csv",
                  "a,b,c\n" + "".join(f"{r},{r*2},{r*3}\n" for r in range(50)))

    if level in ("L1", "L2", "L3"):
        for d in range(30):
            write(vault / "daily" / f"2026-11-{d + 1:02d}.md",
                  f"# 2026-11-{d + 1:02d}\n\nDaily log. [[Note {d:05d}]] #daily\n")
        write(vault / "templates" / "Meeting.md",
              "# {{title}}\n\nDate: {{date}}\n\n## Notes\n")
        write(vault / "templates" / "Book.md",
              "---\ntags: [book]\nrating: 0\n---\n# {{title}}\n")
        extras += ["daily x30", "templates x2"]

    if level == "L2":
        # 1MB note (~10k lines)
        para = " ".join(rng.choices(WORDS, k=18)) + "\n"
        write(vault / "Big Note 1MB.md",
              "# Big Note 1MB\n\n" + "".join(f"Line {n}: {para}" for n in range(11000)))
        # 100x20 table
        header = "| " + " | ".join(f"col{c}" for c in range(20)) + " |"
        sep = "|" + "---|" * 20
        rows = ["| " + " | ".join(f"r{r}c{c}" for c in range(20)) + " |"
                for r in range(100)]
        write(vault / "Wide Table 100x20.md",
              "# Wide Table\n\n" + "\n".join([header, sep] + rows) + "\n")
        # 500 wikilinks
        write(vault / "Link Hub 500.md", "# Link Hub\n\n" + "\n".join(
            f"- [[Note {n:05d}]]" for n in range(500)) + "\n")
        # canvas, 500 cards
        nodes, edges = [], []
        for n in range(500):
            nodes.append({"id": f"node{n}", "type": "text",
                          "text": f"Card {n}\n" + " ".join(rng.choices(WORDS, k=8)),
                          "x": (n % 25) * 320, "y": (n // 25) * 220,
                          "width": 280, "height": 160})
            if n:
                edges.append({"id": f"edge{n}", "fromNode": f"node{n-1}",
                              "toNode": f"node{n}"})
        write(vault / "Board 500.canvas",
              json.dumps({"nodes": nodes, "edges": edges}))
        # kanban, 1000 cards over 5 lanes
        lanes = []
        for lane in range(5):
            cards = "\n".join(f"- [ ] Card {lane * 200 + c} #kanban"
                              for c in range(200))
            lanes.append(f"## Lane {lane}\n\n{cards}\n")
        write(vault / "Kanban 1000.md",
              "---\nkanban-plugin: basic\n---\n\n" + "\n".join(lanes)
              + "\n%% kanban:settings\n```\n"
              + '{"kanban-plugin":"basic","lane-width":272}\n```\n%%\n')
        # bases view over the 5k property notes
        write(vault / "Library.base",
              "filters:\n  and:\n    - file.hasTag(\"stress\")\n"
              "properties:\n  rating:\n    displayName: Rating\n"
              "views:\n  - type: table\n    name: All\n"
              "    order: [file.name, status, rating, pages, author]\n"
              "    sort:\n      - property: rating\n        direction: DESC\n")
        extras += ["1MB note", "100x20 table", "500 wikilinks",
                   "canvas 500", "kanban 1000", "bases 5k rows"]

    if level == "L3":
        para = " ".join(rng.choices(WORDS, k=16)) + "\n"
        write(vault / "Huge Note 5MB.md",
              "# Huge Note 5MB\n\n" + "".join(f"Line {n}: {para}" for n in range(50000)))
        deep = vault
        for depth in range(20):
            deep = deep / f"deep-{depth:02d}"
            write(deep / f"Deep Note {depth}.md",
                  f"# Deep {depth}\n\nNested {depth} levels. [[Note 00000]]\n")
        extras += ["5MB/50k-line note", "20-deep nesting"]
        if git:
            env = dict(os.environ, GIT_AUTHOR_NAME="Stress", GIT_AUTHOR_EMAIL="s@s",
                       GIT_COMMITTER_NAME="Stress", GIT_COMMITTER_EMAIL="s@s")
            subprocess.run(["git", "init", "-q", str(vault)], check=True, env=env)
            subprocess.run(["git", "-C", str(vault), "add", "-A"], check=True, env=env)
            subprocess.run(["git", "-C", str(vault), "commit", "-qm", "stress seed"],
                           check=True, env=env)
            extras.append("git repo (1 commit; bulk history is the diff worker's)")

    if level == "L4":
        write(vault / "corrupt-frontmatter.md",
              "---\ntags: [unclosed\n: : :\n\t- tab\n---\n# Corrupt FM\n\nBody.\n")
        write(vault / "unclosed-frontmatter.md",
              "---\ntags: [x]\n# never closed\n\nBody that looks like frontmatter.\n")
        (vault / ".mindvault").mkdir(parents=True, exist_ok=True)
        write(vault / ".mindvault" / "state.json", "{not json at all!!!")
        write(vault / "invalid-utf8.md", b"# Title\n\n\xff\xfe\x80 binary \xc3\x28\n")
        write(vault / "bom-crlf.md", b"\xef\xbb\xbf# BOM\r\n\r\nCRLF body.\r\n")
        write(vault / "empty.md", "")
        write(vault / "no-newline.md", "# No trailing newline")
        write(vault / "one-huge-line.md", "# Huge line\n\n" + "x" * 200_000 + "\n")
        write(vault / "emoji-🎉-rtl-مرحبا-cjk-你好.md",
              "# 🎉 مرحبا 你好\n\nUnicode name + RTL content مرحبا بالعالم.\n")
        write(vault / ("long-name-" + "a" * 180 + ".md"), "# Long name\n")
        write(vault / "readonly.md", "# Read only\n\nDo not write.\n")
        os.chmod(vault / "readonly.md", 0o444)
        ro_dir = vault / "readonly-dir"
        write(ro_dir / "inside.md", "# Inside read-only dir\n")
        os.chmod(ro_dir, 0o555)
        # symlink loop + symlink to a note (scan must not hang/duplicate forever)
        try:
            os.symlink(vault, vault / "loop-to-root")
            os.symlink(vault / "folder-000" / "Note 00000.md", vault / "link-note.md")
        except OSError:
            pass
        # huge sparse binary attachment (256MiB logical, ~0 on disk)
        huge = vault / "attachments" / "huge-sparse.bin"
        huge.parent.mkdir(parents=True, exist_ok=True)
        with open(huge, "wb") as fh:
            fh.seek(256 * 1024 * 1024 - 1)
            fh.write(b"\0")
        extras += ["corrupt fm/state", "readonly file+dir", "symlink loop",
                   "256MiB sparse binary", "unicode/RTL/emoji", "invalid utf8"]
    return {"extras": extras}


def vault_files(vault: Path):
    """(relpath, size) for real files, excluding .mindvault/ and .git/,
    never following symlinked dirs (L4 loop)."""
    out = []
    for root, dirs, files in os.walk(vault, followlinks=False):
        dirs[:] = [d for d in dirs if d not in (".mindvault", ".git")
                   and not os.path.islink(os.path.join(root, d))]
        for name in files:
            p = Path(root) / name
            if p.is_symlink():
                continue
            out.append((str(p.relative_to(vault)), p.stat().st_size))
    return sorted(out)


def vault_hash(vault: Path) -> str:
    h = hashlib.sha256()
    for rel, size in vault_files(vault):
        h.update(rel.encode())
        h.update(str(size).encode())
        with open(vault / rel, "rb") as fh:
            for block in iter(lambda: fh.read(1 << 20), b""):
                h.update(block)
    return h.hexdigest()


def ensure_vault(level: str, cache: Path, force: bool, git: bool,
                 verify: bool) -> dict:
    root = cache / level
    vault = root / "vault"
    manifest_path = root / "manifest.json"
    want = dict(level=level, version=GENERATOR_VERSION,
                seed=LEVELS[level]["seed"], git=git)
    if not force and manifest_path.exists() and vault.is_dir():
        try:
            old = json.loads(manifest_path.read_text())
        except (OSError, ValueError):
            old = {}
        if all(old.get(k) == v for k, v in want.items()):
            files = vault_files(vault)
            if len(files) == old["files"] and sum(s for _, s in files) == old["bytes"]:
                if not verify or vault_hash(vault) == old["hash"]:
                    return {**old, "cache_hit": True, "gen_s": 0.0,
                            "vault": str(vault)}
    # (re)generate: clear read-only bits first (L4), never follow symlinks
    if root.exists():
        for dirpath, dirnames, filenames in os.walk(root):
            os.chmod(dirpath, 0o755)
            for name in filenames:
                p = os.path.join(dirpath, name)
                if not os.path.islink(p):
                    os.chmod(p, 0o644)
        shutil.rmtree(root)
    vault.mkdir(parents=True)
    t0 = time.perf_counter()
    info = gen_vault(level, vault, git)
    gen_s = time.perf_counter() - t0
    files = vault_files(vault)
    manifest = {**want, "files": len(files),
                "notes": sum(1 for r, _ in files if r.endswith(".md")),
                "bytes": sum(s for _, s in files),
                "hash": vault_hash(vault), "extras": info["extras"]}
    root.mkdir(parents=True, exist_ok=True)
    manifest_path.write_text(json.dumps(manifest, indent=2))
    return {**manifest, "cache_hit": False, "gen_s": round(gen_s, 3),
            "vault": str(vault)}


# --------------------------------------------------------------------------
# runner
# --------------------------------------------------------------------------

def run_step(argv, timeout, env=None, cwd=None):
    """Run with watchdog; return wall/RSS/exit/stdout. Hang = killed, fail."""
    t0 = time.perf_counter()
    # Temp files, not pipes: `list`/`backlinks --json` on a big vault
    # emit >64KiB and would deadlock against an undrained pipe.
    import tempfile
    out_f = tempfile.TemporaryFile(mode="w+")
    err_f = tempfile.TemporaryFile(mode="w+")
    proc = subprocess.Popen(argv, stdout=out_f, stderr=err_f,
                            text=True, env=env, cwd=cwd, start_new_session=True)
    peak_kb = 0
    status = Path(f"/proc/{proc.pid}/status")
    timed_out = False
    while proc.poll() is None:
        try:
            for line in status.read_text().splitlines():
                if line.startswith("VmHWM:"):
                    peak_kb = max(peak_kb, int(line.split()[1]))
        except OSError:
            pass
        if time.perf_counter() - t0 > timeout:
            timed_out = True
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except OSError:
                pass
            break
        time.sleep(0.005)
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        pass
    out_f.seek(0)
    err_f.seek(0)
    out, err = out_f.read(), err_f.read()
    out_f.close()
    err_f.close()
    return dict(wall_s=round(time.perf_counter() - t0, 3),
                peak_rss_mib=round(peak_kb / 1024, 1) if peak_kb else None,
                exit=proc.returncode, timeout=timed_out,
                stdout=out, stderr=err[-2000:])


def pct(values, q):
    if not values:
        return None
    s = sorted(values)
    return s[min(len(s) - 1, int(q * len(s)))]


SHIPPED_BINS = ("markdown-editor", "mindvault", "mindvault-mcp")
EXAMPLE_BINS = ("shot", "leak_check")


def infer_profile(path: Path | None) -> str:
    """Profile from a binary path; bin-dir copies are honestly unknown
    unless the path itself says debug/release."""
    if path is None:
        return "missing"
    parts = set(path.parts)
    if "release" in parts:
        return "release"
    if "debug" in parts:
        return "debug"
    return "unknown (bin-dir copy)"


def find_bin(name: str, bin_dir: Path | None,
             profile: str | None = None) -> Path | None:
    candidates = []
    if bin_dir:
        candidates += [bin_dir / name, bin_dir / "examples" / name]
    env_dir = os.environ.get("MV_STRESS_BIN_DIR")
    if env_dir:
        candidates += [Path(env_dir) / name, Path(env_dir) / "examples" / name]
    target = Path(os.environ.get(
        "CARGO_TARGET_DIR", REPO / "target"))
    # An explicit --profile searches that profile FIRST: before Wave 15
    # debug always won, so a "release footprint" run could silently
    # measure debug binaries. Without a profile, keep the old order.
    profiles = [profile] if profile in ("debug", "release") else []
    profiles += [p for p in ("debug", "release") if p not in profiles]
    for prof in profiles:
        candidates += [target / prof / name,
                       target / prof / "examples" / name]
    for c in candidates:
        if c.is_file() and os.access(c, os.X_OK):
            return c
    found = shutil.which(name)
    return Path(found) if found else None


def check(name, value, budget, unit, results, invert=False):
    ok = value is not None and (value >= budget if invert else value <= budget)
    results.append(dict(name=name, value=value, budget=budget, unit=unit,
                        pass_=bool(ok)))
    return ok


_RSS_RE = re.compile(
    r"rss start ([\d.]+) (B|KiB|MiB|GiB) peak ([\d.]+) (B|KiB|MiB|GiB) "
    r"end ([\d.]+) (B|KiB|MiB|GiB)\s+slope ([+-]?[\d.]+) KiB/min "
    r"over (\d+) fitted samples\s+(PLATEAU|GROWING)")


def _to_mib(value: str, unit: str) -> float:
    scale = {"B": 1 / 1048576, "KiB": 1 / 1024, "MiB": 1.0, "GiB": 1024.0}
    return round(float(value) * scale[unit], 1)


def parse_idle_stdout(stdout: str) -> dict:
    """Idle CPU + soak RSS from leak_check output. The RSS line is the
    open/edit/search/graph soak (end ~= just before the parked tail),
    NOT a sample taken inside the parked window; label it as such."""
    cpu = None
    for line in stdout.splitlines():
        if line.startswith("idle cpu ") and "%" in line:
            try:
                cpu = float(line.split()[2].rstrip("%"))
            except (IndexError, ValueError):
                pass
    out: dict = dict(cpu_pct=cpu, window_s=5.0)
    m = _RSS_RE.search(stdout)
    if m:
        out.update(
            rss_start_mib=_to_mib(m.group(1), m.group(2)),
            rss_peak_mib=_to_mib(m.group(3), m.group(4)),
            rss_end_mib=_to_mib(m.group(5), m.group(6)),
            rss_slope_kib_per_min=float(m.group(7)),
            rss_verdict=m.group(9),
            rss_note="soak start/peak/end (end ~= pre-park), 40 notes")
    return out


def binary_info(path: Path | None, gzip_size: bool = False) -> dict:
    if path is None or not path.is_file():
        return dict(path=str(path) if path else None, bytes=None,
                    profile=infer_profile(path))
    info = dict(path=str(path), bytes=path.stat().st_size,
                profile=infer_profile(path),
                mtime=datetime.datetime.fromtimestamp(
                    path.stat().st_mtime, datetime.timezone.utc).isoformat())
    if gzip_size:
        info["gzip_bytes"] = _gzip_len(path)
    return info


def _gzip_len(path: Path) -> int:
    """Compressed size (download-size proxy) without writing a file."""
    total = 0

    class Sink:
        def write(self, data):
            nonlocal total
            total += len(data)
            return len(data)

        def flush(self):
            pass

    with open(path, "rb") as fh, gzip.GzipFile(
            filename="", mode="wb", compresslevel=6, fileobj=Sink()) as gz:
        shutil.copyfileobj(fh, gz, 1 << 20)
    return total


def host_info(label: str | None) -> dict:
    mem = {}
    try:
        for line in Path("/proc/meminfo").read_text().splitlines():
            k, _, v = line.partition(":")
            if k in ("MemTotal", "MemAvailable"):
                mem[k] = int(v.split()[0]) // 1024  # MiB
    except OSError:
        pass
    try:
        rev = subprocess.run(["git", "-C", str(REPO), "rev-parse",
                              "--short", "HEAD"], capture_output=True,
                             text=True, timeout=10).stdout.strip() or None
    except (OSError, subprocess.TimeoutExpired):
        rev = None
    return dict(label=label or "unlabelled",
                uname=os.uname().sysname + " " + os.uname().machine,
                cpus=os.cpu_count(),
                loadavg=[round(x, 2) for x in os.getloadavg()],
                mem_total_mib=mem.get("MemTotal"),
                mem_available_mib=mem.get("MemAvailable"),
                git_rev=rev,
                timestamp_utc=datetime.datetime.now(
                    datetime.timezone.utc).isoformat(timespec="seconds"))


def measure_idle(args, env: dict) -> dict:
    """Parked idle CPU + RSS (battery proxy) via leak_check's soak
    tail: real app mounted, 20 open/edit/search/graph cycles, then a
    5s parked sleep sampling /proc/self/stat. (Sampling the shot
    example instead would measure its fake-clock settle loop, which
    busy-advances frames — not idle.)"""
    leak = find_bin("leak_check", Path(args.bin_dir) if args.bin_dir else None,
                    getattr(args, "profile", None))
    if leak is None:
        return dict(error="leak_check example not found", cpu_pct=None)
    r = run_step([str(leak), "--notes", "40", "--kb", "16",
                  "--cycles", "20"], TIMEOUTS["leak"], env=env)
    rss_line = next((ln for ln in r["stdout"].splitlines()
                     if ln.startswith("rss start ")), None)
    return {**parse_idle_stdout(r["stdout"]), "rss_line": rss_line,
            "wall_s": r["wall_s"], "exit": r["exit"],
            "stdout_tail": r["stdout"][-800:]}


def footprint(vault: Path, cli: Path | None, shot: Path | None,
              bin_dir: Path | None = None, profile: str | None = None,
              gzip_sizes: bool = False) -> dict:
    """On-disk footprint: every shipped binary (GUI/CLI/MCP -- the GUI
    is the one users install, and was missing before Wave 15), the
    harness examples, and the persisted search index."""
    def size(p):
        return p.stat().st_size if p and p.is_file() else None
    index = vault / ".mindvault" / "search-index.json"
    bins = {}
    for name in SHIPPED_BINS + EXAMPLE_BINS:
        path = cli if name == "mindvault" and cli else \
            shot if name == "shot" and shot else \
            find_bin(name, bin_dir, profile)
        bins[name] = binary_info(path, gzip_size=gzip_sizes
                                 and name in SHIPPED_BINS)
    shipped = [bins[n]["bytes"] for n in SHIPPED_BINS]
    return dict(cli_bin_bytes=size(cli), shot_bin_bytes=size(shot),
                search_index_bytes=size(index), binaries=bins,
                shipped_total_bytes=(sum(shipped)
                                     if all(shipped) else None))


def perf_md(result: dict) -> str:
    """Instant-everything table from a run_level result (Wave 13)."""
    s, v = result["steps"], result["vault"]
    def med(label):
        step = s.get(label, {})
        return f"{step['median_s']}s" if "median_s" in step else "—"
    search = s.get("cli_search_all", {})
    graph = s.get("shot_graph", {})
    main = s.get("shot_main", {})
    idle = s.get("idle", {})
    foot = s.get("footprint", {})
    def mib(b):
        return f"{b / 1048576:.1f} MiB" if b else "—"
    host = result["host"]
    lines = [f"# MindVault perf budgets — {result['level']} "
             f"({v['notes']} notes) — "
             f"{'PASS' if result['passed'] else 'FAIL'}", "",
             f"Host: **{host.get('label', 'unlabelled')}**, {host['uname']}, "
             f"{host['cpus']} CPUs, load {host.get('loadavg')}, "
             f"profile **{result.get('profile') or 'unspecified'}**, "
             f"renderer {result.get('renderer', '?')}, "
             f"rev {host.get('git_rev')}, {host.get('timestamp_utc')}. "
             "Cold CLI = process start + scan/index (+ BM25 sync for "
             "search); shot = headless GUI incl. settle (wall-minus-settle "
             "is an upper bound on startup-to-settled-frame, not a "
             "first-frame time).", ""]
    for w in result.get("warnings", []):
        lines.append(f"> ⚠ {w}")
    if result.get("warnings"):
        lines.append("")
    lines += ["| surface | value |", "|---|---|",
             f"| process startup, cold CLI (--version min/median) | "
             f"{s.get('cli_startup_version', {}).get('min_s', '—')}s / "
             f"{med('cli_startup_version')} |",
             f"| vault scan+index (stats median) | {med('cli_stats_index')} |",
             f"| cold search p50/p95 | {search.get('p50_s', '—')}s / "
             f"{search.get('p95_s', '—')}s |",
             f"| engine+query est | {search.get('engine_plus_query_est_ms', '—')}ms |",
             f"| GUI shot main wall (minus settle) / peak RSS | "
             f"{main.get('wall_s', '—')}s ({main.get('wall_minus_settle_s', '—')}s) / "
             f"{main.get('peak_rss_mib', '—')} MiB |",
             f"| GUI shot graph wall (minus settle) / peak RSS | "
             f"{graph.get('wall_s', '—')}s ({graph.get('wall_minus_settle_s', '—')}s) / "
             f"{graph.get('peak_rss_mib', '—')} MiB |",
             f"| idle CPU (% one core, parked 5s) | {idle.get('cpu_pct', '—')}% |",
             f"| idle/soak RSS start/peak/end (40 notes) | "
             f"{idle.get('rss_start_mib', '—')} / {idle.get('rss_peak_mib', '—')} / "
             f"{idle.get('rss_end_mib', '—')} MiB ({idle.get('rss_verdict', '—')}) |",
             f"| shipped binaries GUI/CLI/MCP (total) | "
             + " / ".join(mib(foot.get("binaries", {}).get(n, {}).get("bytes"))
                          for n in SHIPPED_BINS)
             + f" ({mib(foot.get('shipped_total_bytes'))}) |",
             f"| persisted search index | {mib(foot.get('search_index_bytes'))} |",
             "", md_table(result)]
    return "\n".join(lines) + "\n"


def run_level(level, args) -> dict:
    host = host_info(getattr(args, "label", None))  # load at run START
    vault_info = ensure_vault(level, Path(args.cache), args.force, args.git,
                              args.verify)
    vault = Path(vault_info["vault"])
    budget = BUDGETS[level]
    checks: list[dict] = []
    steps: dict = {}
    hash_before = vault_hash(vault)
    reps = 3 if args.quick else 5

    if not vault_info["cache_hit"]:
        check("generation", vault_info["gen_s"], budget["gen"], "s", checks)

    bin_dir = Path(args.bin_dir) if args.bin_dir else None
    profile = getattr(args, "profile", None)
    cli = find_bin("mindvault", bin_dir, profile)
    stats_median = None
    if args.no_cli:
        steps["cli"] = {"skipped": True}
    elif cli is None:
        steps["cli"] = {"error": "mindvault binary not found "
                        "(build: cargo build -p markdown-editor --bin mindvault)"}
        check("cli present", None, 1, "", checks)
    else:
        cli_timeout = TIMEOUTS["cli"][level]
        base = [str(cli), "--vault", str(vault), "--json"]

        def cli_step(label, argv, repeat=1):
            runs = [run_step(argv, cli_timeout) for _ in range(repeat)]
            walls = [r["wall_s"] for r in runs]
            entry = dict(min_s=min(walls), median_s=pct(walls, 0.5),
                         p95_s=pct(walls, 0.95),
                         max_s=max(walls), walls=walls,
                         peak_rss_mib=max((r["peak_rss_mib"] or 0) for r in runs),
                         exit=runs[-1]["exit"], timeout=any(r["timeout"] for r in runs),
                         stdout_tail=runs[-1]["stdout"][-500:],
                         stderr_tail=runs[-1]["stderr"][-500:])
            steps[label] = entry
            if entry["timeout"] or entry["exit"] not in (0, 1):
                check(f"{label} completes", None, 1, "", checks)
            return runs[-1]

        # Process startup alone (no vault): the floor under every
        # cold-CLI number and the closest headless proxy for the
        # binary's own cold start before vault scan/index.
        cli_step("cli_startup_version", [str(cli), "--version"], reps)
        check("process startup (cli --version median)",
              steps["cli_startup_version"]["median_s"],
              PERF_BUDGETS["startup_s"], "s", checks)
        last = cli_step("cli_stats_index", base + ["stats"], reps)
        stats_median = steps["cli_stats_index"]["median_s"]
        check("vault scan+index (cli stats median)", stats_median,
              budget["index"], "s", checks)
        try:
            stats = json.loads(last["stdout"])
            steps["cli_stats_index"]["stats"] = stats
            expected = vault_info["notes"]
            # MAX_INDEXED_NOTES=20k cap: L3 truncation is a known,
            # silent cap (scenario audit) -- report, don't fail here;
            # the fix crew owns the notice. Below the cap, all notes
            # must be indexed.
            if expected <= 20000:
                check("indexed notes == generated", stats.get("notes"),
                      expected, "notes", checks, invert=True)
            else:
                steps["cli_stats_index"]["note_cap"] = (
                    f"generated {expected}, indexed {stats.get('notes')} "
                    "(20k MAX_INDEXED_NOTES cap)")
        except ValueError:
            check("cli stats JSON parses", None, 1, "", checks)
        cli_step("cli_list", base + ["list"], 1 if args.quick else 3)
        cli_step("cli_tags", base + ["tags"], 1 if args.quick else 3)
        cli_step("cli_backlinks", base + ["backlinks", "Note 00000"],
                 1 if args.quick else 3)
        queries = {"common": "vault", "rare": "quixotic zephyr",
                   "tag": "tag:stress", "phrase": "'needle phrase'"}
        search_walls = []
        for label, q in queries.items():
            cli_step(f"cli_search_{label}", base + ["search", q, "--limit", "50"], reps)
            search_walls += steps[f"cli_search_{label}"]["walls"]
        steps["cli_search_all"] = dict(
            p50_s=pct(search_walls, 0.5), p95_s=pct(search_walls, 0.95),
            note="cold CLI: process start + index build + query")
        if stats_median is not None:
            # Info only: median search - median stats ~= BM25 engine
            # build + query (engine tokenises every body per CLI call;
            # in-app it is cached, so this is NOT warm search latency).
            query_ms = round(max(0.0, (pct(search_walls, 0.5) - stats_median)) * 1000, 1)
            steps["cli_search_all"]["engine_plus_query_est_ms"] = query_ms
            check("cold CLI search p95 (index+engine+query)",
                  steps["cli_search_all"]["p95_s"], budget["search_p95"],
                  "s", checks)

    # GUI shot(s)
    if not args.no_shot:
        shot = find_bin("shot", bin_dir, profile)
        if shot is None:
            steps["shot"] = {"error": "shot example not found "
                             "(cargo build -p markdown-editor --example shot)"}
            check("shot present", None, 1, "", checks)
        else:
            shots_dir = Path(args.shots) if args.shots else Path(args.out) / "shots"
            shots_dir.mkdir(parents=True, exist_ok=True)
            home = Path(args.cache) / level / "home"
            cfg = home / ".config" / "mindvault"
            cfg.mkdir(parents=True, exist_ok=True)
            (cfg / "state.json").write_text(json.dumps({"vault_path": str(vault)}))
            env = dict(os.environ, HOME=str(home),
                       SHOT_SETTLE_MS="1500", SHOT_STATS="1",
                       SHOT_TABS=str(LEVELS[level]["tabs"]),
                       SHOT_APPEARANCE="dark")
            # Renderer: lavapipe (software) by default so headless VM/CI
            # runs work; `--vk-icd system` on a real desktop leaves the
            # system Vulkan driver in place (hardware GPU numbers).
            vk_icd = getattr(args, "vk_icd", None)
            if vk_icd == "system":
                env.pop("VK_ICD_FILENAMES", None)
            else:
                env["VK_ICD_FILENAMES"] = vk_icd or \
                    "/usr/share/vulkan/icd.d/lvp_icd.json"
            variants = [("main", {})]
            if not args.quick or level in ("L1", "L2"):
                variants.append(("search", {"SHOT_SEARCH": "quixotic"}))
            # Graph is a perf-budget surface (Wave 13): measure it in
            # quick runs too at L1/L2, not only full runs.
            if level in ("L1", "L2") or (level == "L3" and not args.quick):
                variants.append(("graph", {"SHOT_GRAPH": "global"}))
            if level == "L2" and not args.quick:
                variants += [
                    ("canvas", {"MINDVAULT_OPEN_CANVAS": str(vault / "Board 500.canvas")}),
                    ("kanban", {"MINDVAULT_OPEN_KANBAN": str(vault / "Kanban 1000.md")}),
                    ("base", {"MINDVAULT_OPEN_BASE": str(vault / "Library.base")}),
                ]
            for label, extra in variants:
                png = shots_dir / f"{level.lower()}-{label}.png"
                r = run_step([str(shot), str(png)], TIMEOUTS["shot"][level],
                             env={**env, **extra})
                ok_png = png.is_file() and png.stat().st_size > 10000
                steps[f"shot_{label}"] = dict(
                    wall_s=r["wall_s"], settle_s=1.5,
                    wall_minus_settle_s=round(max(0.0, r["wall_s"] - 1.5), 3),
                    peak_rss_mib=r["peak_rss_mib"],
                    exit=r["exit"], timeout=r["timeout"], png=str(png),
                    png_bytes=png.stat().st_size if png.exists() else 0,
                    stderr_tail=r["stderr"][-500:])
                if r["timeout"] or r["exit"] != 0 or not ok_png:
                    check(f"shot {label} completes", None, 1, "", checks)
                if label == "main":
                    check("shot main wall", r["wall_s"], budget["shot"], "s", checks)
                    check("shot main peak RSS", r["peak_rss_mib"],
                          budget["rss"], "MiB", checks)
                if label == "graph":
                    check("shot graph wall", r["wall_s"],
                          PERF_BUDGETS["graph_shot_s"], "s", checks)
                    check("shot graph peak RSS", r["peak_rss_mib"],
                          PERF_BUDGETS["graph_rss_mib"], "MiB", checks)
            if getattr(args, "idle", False):
                steps["idle"] = measure_idle(args, env)
                check("idle CPU (% of one core, parked)",
                      steps["idle"].get("cpu_pct"),
                      PERF_BUDGETS["idle_cpu_pct"], "%", checks)

    # leak check (mini-soak; full L5 soak is a separate worker)
    if not args.no_leak:
        leak = find_bin("leak_check", bin_dir, profile)
        if leak is None:
            steps["leak"] = {"error": "leak_check example not found"}
            check("leak_check present", None, 1, "", checks)
        else:
            notes = {"L0": 40, "L1": 100, "L2": 100, "L3": 100, "L4": 40}[level]
            env = dict(os.environ)
            if getattr(args, "vk_icd", None) != "system":
                env["VK_ICD_FILENAMES"] = getattr(args, "vk_icd", None) or \
                    "/usr/share/vulkan/icd.d/lvp_icd.json"
            r = run_step([str(leak), "--notes", str(notes), "--rounds", "3",
                          "--kb", "16"], TIMEOUTS["leak"], env=env)
            rss = []
            for line in r["stdout"].splitlines():
                if "close-all" in line and "rss" in line:
                    try:
                        rss.append(float(line.split("rss")[1].split()[0]))
                    except (IndexError, ValueError):
                        pass
            slope = round(rss[-1] - rss[0], 1) if len(rss) >= 2 else None
            steps["leak"] = dict(wall_s=r["wall_s"], exit=r["exit"],
                                 timeout=r["timeout"], close_rss_mib=rss,
                                 slope_mib=slope, stdout_tail=r["stdout"][-800:],
                                 stderr_tail=r["stderr"][-500:])
            if r["timeout"] or r["exit"] != 0:
                check("leak_check completes", None, 1, "", checks)
            check("leak close-all RSS slope (3 rounds)", slope,
                  budget["slope"], "MiB", checks)

    steps["footprint"] = footprint(
        vault, cli, find_bin("shot", bin_dir, profile),
        bin_dir=bin_dir, profile=profile,
        gzip_sizes=getattr(args, "gzip_sizes", False))
    # A release-footprint run that found debug/unknown shipped binaries
    # must fail loudly, not publish debug sizes as release sizes.
    if profile == "release":
        bad = [n for n in SHIPPED_BINS
               if steps["footprint"]["binaries"][n]["profile"] != "release"]
        check("shipped binaries are release-profile", 0 if bad else 1, 1,
              "", checks, invert=True)
    hash_after = vault_hash(vault)
    steps["data_loss"] = dict(hash_before=hash_before, hash_after=hash_after,
                              identical=hash_before == hash_after)
    check("vault unchanged by run (excl .mindvault/)",
          1 if hash_before == hash_after else 0, 1, "", checks, invert=True)

    renderer = ("system Vulkan (hardware, --vk-icd system)"
                if getattr(args, "vk_icd", None) == "system"
                else "lavapipe software Vulkan (headless)")
    warnings = []
    bin_profiles = {n: steps["footprint"]["binaries"][n]["profile"]
                    for n in SHIPPED_BINS}
    if "debug" in bin_profiles.values():
        warnings.append("DEBUG binaries measured: sizes/RSS/times are an "
                        "upper bound, NOT the shipped release footprint.")
    if "unknown (bin-dir copy)" in bin_profiles.values():
        warnings.append("bin-dir copies: profile unknown from path; "
                        "record how they were built before publishing.")
    if renderer.startswith("lavapipe"):
        warnings.append("lavapipe software renderer: GUI RSS/wall include "
                        "software-Vulkan buffers a hardware GPU would hold "
                        "in VRAM; not a real-desktop idle number.")
    if host["loadavg"] and host["cpus"] and host["loadavg"][0] > host["cpus"]:
        warnings.append(f"host load {host['loadavg'][0]} > {host['cpus']} CPUs "
                        "at run start: times are contention-inflated.")
    if host["label"] == "unlabelled":
        warnings.append("no --label: say VM/laptop/CI before publishing.")
    return dict(schema=1, level=level, quick=args.quick, vault=vault_info,
                steps=steps, checks=checks,
                passed=all(c["pass_"] for c in checks), host=host,
                profile=profile, binary_profiles=bin_profiles,
                renderer=renderer, warnings=warnings)


# --------------------------------------------------------------------------
# footprint record + Obsidian comparison (Wave 15)
# --------------------------------------------------------------------------

# Metric key -> (label, unit, lower_is_better). The Obsidian side fills
# the same keys by hand per docs/obsidian-comparison.md; `compare`
# refuses to tabulate runs whose vault/host do not match, so a
# comparison can never silently mix vaults or machines.
COMPARE_METRICS = {
    "cold_start_s": ("cold start (median of reps; methods must match)", "s"),
    "vault_open_s": ("10k vault open / scan+index (median)", "s"),
    "search_p50_s": ("search latency p50 (same queries)", "s"),
    "search_p95_s": ("search latency p95 (same queries)", "s"),
    "graph_open_s": ("global graph open/render", "s"),
    "idle_rss_mib": ("idle RSS (methods must match)", "MiB"),
    "idle_cpu_pct": ("idle CPU (% of one core, parked)", "%"),
    "install_bytes": ("installed size on disk", "B"),
}


def footprint_record(result: dict) -> dict:
    """Flat, comparable record from a run_level result. MindVault's
    GUI numbers here are the headless shot/leak_check proxies; the
    record says so, and docs/obsidian-comparison.md defines the
    real-desktop equivalents to measure on the laptop."""
    st, foot = result["steps"], result["steps"].get("footprint", {})
    idle = st.get("idle", {})
    def g(step, key):
        return st.get(step, {}).get(key)
    return dict(
        schema=1, app="MindVault",
        version=(st.get("cli_startup_version", {})
                 .get("stdout_tail", "").strip().splitlines() or [None])[0],
        host_label=result["host"].get("label"),
        profile=result.get("profile"),
        binary_profiles=result.get("binary_profiles"),
        renderer=result.get("renderer"),
        git_rev=result["host"].get("git_rev"),
        timestamp_utc=result["host"].get("timestamp_utc"),
        vault=dict(notes=result["vault"]["notes"],
                   hash=result["vault"]["hash"],
                   level=result["level"]),
        metrics=dict(
            cold_start_s=g("cli_startup_version", "median_s"),
            cold_start_min_s=g("cli_startup_version", "min_s"),
            gui_shot_wall_minus_settle_s=g("shot_main",
                                           "wall_minus_settle_s"),
            vault_open_s=g("cli_stats_index", "median_s"),
            search_p50_s=st.get("cli_search_all", {}).get("p50_s"),
            search_p95_s=st.get("cli_search_all", {}).get("p95_s"),
            graph_open_s=g("shot_graph", "wall_minus_settle_s"),
            graph_peak_rss_mib=g("shot_graph", "peak_rss_mib"),
            main_peak_rss_mib=g("shot_main", "peak_rss_mib"),
            idle_rss_mib=idle.get("rss_end_mib"),
            idle_cpu_pct=idle.get("cpu_pct"),
            install_bytes=foot.get("shipped_total_bytes"),
            search_index_bytes=foot.get("search_index_bytes")),
        binaries=foot.get("binaries", {}),
        warnings=result.get("warnings", []),
        passed=result["passed"],
        method=("cold_start/vault_open/search = cold CLI medians; "
                "graph = headless shot wall minus 1.5s settle; "
                "idle RSS = leak_check soak end (40 notes); "
                "see docs/benchmarks.md"))


def obsidian_template() -> dict:
    return dict(
        schema=1, app="Obsidian", version="<fill: Obsidian version>",
        host_label="<fill: same label as the MindVault run, e.g. laptop>",
        profile="release (installed build)",
        renderer="<fill: hardware GPU / compositor>",
        git_rev=None, timestamp_utc="<fill: ISO-8601 UTC>",
        vault=dict(notes="<fill: must equal MindVault run>",
                   hash="<fill: copy from MindVault footprint.json; "
                        "the vault copy must be byte-identical>",
                   level="L2"),
        metrics={k: None for k in COMPARE_METRICS},
        warnings=[], passed=None,
        method="<fill: reps, queries, settle/idle windows; "
               "protocol in docs/obsidian-comparison.md>")


def compare_records(mv: dict, ob: dict,
                    allow_different_host: bool = False) -> tuple[str, list[str]]:
    """Return (markdown, problems). Problems = reasons the comparison
    is NOT publishable; the table is still rendered, bannered."""
    problems = []
    for side, rec in (("MindVault", mv), ("Obsidian", ob)):
        if rec.get("schema") != 1:
            problems.append(f"{side}: schema != 1")
        if not rec.get("vault", {}).get("hash"):
            problems.append(f"{side}: vault hash missing")
    if mv.get("vault", {}).get("hash") != ob.get("vault", {}).get("hash"):
        problems.append("vault hashes differ: not the same vault copy")
    if mv.get("vault", {}).get("notes") != ob.get("vault", {}).get("notes"):
        problems.append("note counts differ")
    if mv.get("host_label") != ob.get("host_label"):
        problems.append(
            f"host labels differ ({mv.get('host_label')!r} vs "
            f"{ob.get('host_label')!r}): not the same machine/session")
    if mv.get("profile") != "release":
        problems.append(
            f"MindVault profile is {mv.get('profile')!r}, not release: "
            "debug numbers must not be compared against Obsidian")
    lines = ["# MindVault vs Obsidian — same-vault comparison", ""]
    if problems:
        lines += ["> ⛔ NOT PUBLISHABLE — " + "; ".join(problems), ""]
    lines += [f"Vault: {mv.get('vault', {}).get('notes')} notes, "
              f"hash `{str(mv.get('vault', {}).get('hash'))[:16]}…`; "
              f"host {mv.get('host_label')}; MindVault "
              f"{mv.get('profile')}/{mv.get('renderer')}, Obsidian "
              f"{ob.get('version')}/{ob.get('renderer')}.", "",
              "| metric | MindVault | Obsidian |", "|---|---|---|"]
    for key, (label, unit) in COMPARE_METRICS.items():
        def fmt(rec):
            val = rec.get("metrics", {}).get(key)
            if val is None:
                return "— (not measured)"
            if unit == "B":
                return f"{val / 1048576:.1f} MiB"
            return f"{val} {unit}"
        lines.append(f"| {label} | {fmt(mv)} | {fmt(ob)} |")
    lines += ["", "Method (MindVault): " + str(mv.get("method", "")),
              "Method (Obsidian): " + str(ob.get("method", "")),
              "Protocol: docs/obsidian-comparison.md. Lower is better "
              "for every row; unmeasured rows stay blank, never "
              "estimated."]
    return "\n".join(lines) + "\n", problems


# --------------------------------------------------------------------------
# reporting
# --------------------------------------------------------------------------

def md_table(result: dict) -> str:
    v, s = result["vault"], result["steps"]
    lines = [f"## {result['level']} {'(quick)' if result['quick'] else ''} — "
             f"{'PASS' if result['passed'] else 'FAIL'}", "",
             f"Vault: {v['notes']} notes, {v['files']} files, "
             f"{v['bytes'] / 1e6:.1f} MB, cache_hit={v['cache_hit']}"
             + (f", gen {v['gen_s']}s" if not v["cache_hit"] else "")
             + (f"; extras: {', '.join(v['extras'])}" if v.get("extras") else ""),
             "", "| metric | value |", "|---|---|"]
    for label, step in s.items():
        if not isinstance(step, dict):
            continue
        if "error" in step:
            lines.append(f"| {label} | ERROR: {step['error']} |")
        elif "median_s" in step:
            lines.append(f"| {label} | median {step['median_s']}s, "
                         f"p95 {step['p95_s']}s, RSS {step['peak_rss_mib']} MiB |")
        elif label == "cli_search_all":
            lines.append(f"| cli search (cold, all queries) | p50 {step['p50_s']}s, "
                         f"p95 {step['p95_s']}s, engine+query est "
                         f"{step.get('engine_plus_query_est_ms')}ms |")
        elif label.startswith("shot_"):
            lines.append(f"| {label} | {step['wall_s']}s, peak RSS "
                         f"{step['peak_rss_mib']} MiB, png {step['png_bytes']} B |")
        elif label == "leak":
            lines.append(f"| leak_check | {step['wall_s']}s, close RSS "
                         f"{step['close_rss_mib']} MiB, slope {step['slope_mib']} MiB |")
        elif label == "idle":
            lines.append(f"| idle | cpu {step.get('cpu_pct')}% of one core "
                         f"over {step.get('window_s')}s parked, soak RSS "
                         f"{step.get('rss_start_mib')}/{step.get('rss_peak_mib')}/"
                         f"{step.get('rss_end_mib')} MiB "
                         f"({step.get('rss_verdict')}) |")
        elif label == "footprint":
            bins = step.get("binaries", {})
            lines.append("| footprint | " + ", ".join(
                f"{n} {bins.get(n, {}).get('bytes')} B "
                f"({bins.get(n, {}).get('profile')})"
                for n in SHIPPED_BINS)
                + f", search index {step.get('search_index_bytes')} B |")
        elif label == "data_loss":
            lines.append(f"| data loss | identical={step['identical']} |")
    stats = s.get("cli_stats_index", {}).get("stats")
    if stats:
        lines.append(f"| cli stats | {stats} |")
    cap = s.get("cli_stats_index", {}).get("note_cap")
    if cap:
        lines.append(f"| note cap | {cap} |")
    lines += ["", "| budget check | value | budget | verdict |",
              "|---|---|---|---|"]
    for c in result["checks"]:
        lines.append(f"| {c['name']} | {c['value']} {c['unit']} | "
                     f"{c['budget']} {c['unit']} | "
                     f"{'✅ pass' if c['pass_'] else '❌ FAIL'} |")
    return "\n".join(lines) + "\n"


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("command",
                    choices=["gen", "run", "report", "perf",
                             "footprint", "compare"])
    ap.add_argument("--level", default=None, choices=sorted(LEVELS),
                    help="default L0 (L2 for perf: the 10k-note vault)")
    ap.add_argument("--quick", action="store_true",
                    help="fewer reps / shots; L0+L1 target <3min total")
    ap.add_argument("--out", default=str(DEFAULT_CACHE / "results"))
    ap.add_argument("--shots", default=None, help="screenshot dir (default <out>/shots)")
    ap.add_argument("--cache", default=str(DEFAULT_CACHE))
    ap.add_argument("--bin-dir", default=None,
                    help="dir containing mindvault / examples/shot etc.")
    ap.add_argument("--force", action="store_true", help="regenerate vault")
    ap.add_argument("--verify", action="store_true",
                    help="rehash cached vault before trusting it")
    ap.add_argument("--git", action="store_true",
                    help="L3: init a git repo in the vault")
    ap.add_argument("--no-shot", action="store_true")
    ap.add_argument("--no-cli", action="store_true", help="skip CLI steps (shot/leak only)")
    ap.add_argument("--no-leak", action="store_true")
    ap.add_argument("--idle", action="store_true",
                    help="also sample parked idle CPU/RSS (shot, ~9s)")
    ap.add_argument("--profile", choices=["debug", "release"], default=None,
                    help="binary profile to measure; searched first and "
                         "labelled in output (release fails if shipped "
                         "binaries are not release-profile)")
    ap.add_argument("--label", default=None,
                    help="host label for publication, e.g. VM or laptop")
    ap.add_argument("--vk-icd", default=None,
                    help="'system' for the real GPU driver (laptop), or "
                         "an ICD path; default lavapipe software Vulkan")
    ap.add_argument("--gzip-sizes", action="store_true",
                    help="also measure gzip size of shipped binaries "
                         "(download-size proxy; footprint implies it)")
    ap.add_argument("--mindvault", default=None,
                    help="compare: MindVault footprint.json")
    ap.add_argument("--obsidian", default=None,
                    help="compare: filled Obsidian JSON (see --template)")
    ap.add_argument("--template", action="store_true",
                    help="compare: print the Obsidian-side JSON template")
    ap.add_argument("--allow-different-host", action="store_true",
                    help="compare: tabulate despite host-label mismatch "
                         "(still bannered as not publishable)")
    args = ap.parse_args(argv)
    if args.level is None:
        args.level = "L2" if args.command in ("perf", "footprint") else "L0"
    if args.command in ("perf", "footprint"):
        args.idle = True
    if args.command == "footprint":
        args.gzip_sizes = True
    if args.command == "compare":
        if args.template:
            print(json.dumps(obsidian_template(), indent=2))
            return 0
        if not (args.mindvault and args.obsidian):
            print("compare needs --mindvault and --obsidian "
                  "(or --template)", file=sys.stderr)
            return 2
        mv = json.loads(Path(args.mindvault).read_text())
        ob = json.loads(Path(args.obsidian).read_text())
        md, problems = compare_records(
            mv, ob, allow_different_host=args.allow_different_host)
        out = Path(args.out)
        out.mkdir(parents=True, exist_ok=True)
        (out / "comparison.md").write_text(md)
        print(md)
        print(f"wrote {out / 'comparison.md'}")
        return 1 if problems else 0

    if args.command == "gen":
        info = ensure_vault(args.level, Path(args.cache), args.force,
                            args.git, args.verify)
        print(json.dumps(info, indent=2))
        return 0
    if args.command == "report":
        out = Path(args.out)
        results = [json.loads(p.read_text()) for p in sorted(out.glob("L*.json"))]
        if not results:
            print(f"no L*.json results in {out}", file=sys.stderr)
            return 2
        md = "# MindVault stress results\n\n" + "\n".join(md_table(r) for r in results)
        (out / "report.md").write_text(md)
        print(md)
        return 0 if all(r["passed"] for r in results) else 1

    result = run_level(args.level, args)
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    (out / f"{args.level}.json").write_text(json.dumps(result, indent=2))
    md = perf_md(result) if args.command in ("perf", "footprint") \
        else md_table(result)
    if args.command == "perf":
        (out / "perf.md").write_text(md)
    if args.command == "footprint":
        record = footprint_record(result)
        (out / "footprint.json").write_text(json.dumps(record, indent=2))
        (out / "footprint.md").write_text(md)
        print(f"wrote {out / 'footprint.json'} and {out / 'footprint.md'}")
    (out / f"{args.level}.md").write_text(md)
    print(md)
    print(f"wrote {out / (args.level + '.json')} and {out / (args.level + '.md')}")
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
