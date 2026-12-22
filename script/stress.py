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
import hashlib
import json
import os
import random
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


def find_bin(name: str, bin_dir: Path | None) -> Path | None:
    candidates = []
    if bin_dir:
        candidates += [bin_dir / name, bin_dir / "examples" / name]
    env_dir = os.environ.get("MV_STRESS_BIN_DIR")
    if env_dir:
        candidates += [Path(env_dir) / name, Path(env_dir) / "examples" / name]
    target = Path(os.environ.get(
        "CARGO_TARGET_DIR", REPO / "target"))
    candidates += [target / "debug" / name, target / "debug" / "examples" / name,
                    target / "release" / name, target / "release" / "examples" / name]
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


def measure_idle(args, env: dict) -> dict:
    """Parked idle CPU + RSS (battery proxy) via leak_check's soak
    tail: real app mounted, 20 open/edit/search/graph cycles, then a
    5s parked sleep sampling /proc/self/stat. (Sampling the shot
    example instead would measure its fake-clock settle loop, which
    busy-advances frames — not idle.)"""
    leak = find_bin("leak_check", Path(args.bin_dir) if args.bin_dir else None)
    if leak is None:
        return dict(error="leak_check example not found", cpu_pct=None)
    r = run_step([str(leak), "--notes", "40", "--kb", "16",
                  "--cycles", "20"], TIMEOUTS["leak"], env=env)
    cpu = rss = None
    for line in r["stdout"].splitlines():
        if line.startswith("idle cpu ") and "%" in line:
            try:
                cpu = float(line.split()[2].rstrip("%"))
            except (IndexError, ValueError):
                pass
        if line.startswith("rss start "):
            rss = line
    return dict(cpu_pct=cpu, window_s=5.0, rss_line=rss,
                wall_s=r["wall_s"], exit=r["exit"],
                stdout_tail=r["stdout"][-800:])


def footprint(vault: Path, cli: Path | None, shot: Path | None) -> dict:
    """On-disk footprint: binaries, persisted search index, vault bytes."""
    def size(p):
        return p.stat().st_size if p and p.is_file() else None
    index = vault / ".mindvault" / "search-index.json"
    return dict(cli_bin_bytes=size(cli), shot_bin_bytes=size(shot),
                search_index_bytes=size(index))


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
    lines = [f"# MindVault perf budgets — {result['level']} "
             f"({v['notes']} notes) — "
             f"{'PASS' if result['passed'] else 'FAIL'}", "",
             f"Host: {result['host']['uname']}, {result['host']['cpus']} CPUs. "
             "Cold CLI = process start + scan/index (+ BM25 sync for "
             "search); shot = headless GUI incl. settle. Label profile "
             "(debug/release) and host when publishing.", "",
             "| surface | value |", "|---|---|",
             f"| process startup (--version median) | {med('cli_startup_version')} |",
             f"| vault scan+index (stats median) | {med('cli_stats_index')} |",
             f"| cold search p50/p95 | {search.get('p50_s', '—')}s / "
             f"{search.get('p95_s', '—')}s |",
             f"| engine+query est | {search.get('engine_plus_query_est_ms', '—')}ms |",
             f"| GUI shot main wall / peak RSS | {main.get('wall_s', '—')}s / "
             f"{main.get('peak_rss_mib', '—')} MiB |",
             f"| GUI shot graph wall / peak RSS | {graph.get('wall_s', '—')}s / "
             f"{graph.get('peak_rss_mib', '—')} MiB |",
             f"| idle CPU (% one core, parked) | {idle.get('cpu_pct', '—')}% |",
             f"| CLI binary / persisted search index | "
             f"{mib(foot.get('cli_bin_bytes'))} / "
             f"{mib(foot.get('search_index_bytes'))} |",
             "", md_table(result)]
    return "\n".join(lines) + "\n"


def run_level(level, args) -> dict:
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

    cli = find_bin("mindvault", Path(args.bin_dir) if args.bin_dir else None)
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
            entry = dict(median_s=pct(walls, 0.5), p95_s=pct(walls, 0.95),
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
        shot = find_bin("shot", Path(args.bin_dir) if args.bin_dir else None)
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
                       VK_ICD_FILENAMES="/usr/share/vulkan/icd.d/lvp_icd.json",
                       SHOT_SETTLE_MS="1500", SHOT_STATS="1",
                       SHOT_TABS=str(LEVELS[level]["tabs"]),
                       SHOT_APPEARANCE="dark")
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
                    wall_s=r["wall_s"], peak_rss_mib=r["peak_rss_mib"],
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
        leak = find_bin("leak_check", Path(args.bin_dir) if args.bin_dir else None)
        if leak is None:
            steps["leak"] = {"error": "leak_check example not found"}
            check("leak_check present", None, 1, "", checks)
        else:
            notes = {"L0": 40, "L1": 100, "L2": 100, "L3": 100, "L4": 40}[level]
            env = dict(os.environ,
                       VK_ICD_FILENAMES="/usr/share/vulkan/icd.d/lvp_icd.json")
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
        vault,
        find_bin("mindvault", Path(args.bin_dir) if args.bin_dir else None),
        find_bin("shot", Path(args.bin_dir) if args.bin_dir else None))
    hash_after = vault_hash(vault)
    steps["data_loss"] = dict(hash_before=hash_before, hash_after=hash_after,
                              identical=hash_before == hash_after)
    check("vault unchanged by run (excl .mindvault/)",
          1 if hash_before == hash_after else 0, 1, "", checks, invert=True)

    return dict(level=level, quick=args.quick, vault=vault_info, steps=steps,
                checks=checks, passed=all(c["pass_"] for c in checks),
                host=dict(uname=os.uname().sysname + " " + os.uname().machine,
                          cpus=os.cpu_count()))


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
                         f"over {step.get('window_s')}s parked |")
        elif label == "footprint":
            lines.append(f"| footprint | cli bin {step.get('cli_bin_bytes')} B, "
                         f"search index {step.get('search_index_bytes')} B |")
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
    ap.add_argument("command", choices=["gen", "run", "report", "perf"])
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
    args = ap.parse_args(argv)
    if args.level is None:
        args.level = "L2" if args.command == "perf" else "L0"
    if args.command == "perf":
        args.idle = True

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
    md = perf_md(result) if args.command == "perf" else md_table(result)
    if args.command == "perf":
        (out / "perf.md").write_text(md)
    (out / f"{args.level}.md").write_text(md)
    print(md)
    print(f"wrote {out / (args.level + '.json')} and {out / (args.level + '.md')}")
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
