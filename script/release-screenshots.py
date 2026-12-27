#!/usr/bin/env python3
"""Release screenshots: identical light/dark pairs for website + README.

Captures the real app headlessly through the `shot` example
(app/examples/shot.rs) against a deterministic seed vault, converts
PNG -> WebP (1600x1000, q72), and hosts the results as GitHub Release
assets under the STABLE `website-assets` prerelease tag (fixed
filenames, overwritten with --clobber on every capture) so no image
ever lands in git and README/website URLs never change per release:
  https://github.com/<repo>/releases/download/website-assets/<file>.webp
manifest.json in that release records app version, commit and sha256
per file, so "latest" is always auditable. The website cache-busts
with the manifest asset updated_at from the GitHub API.

    script/release-screenshots.py                 # dry-run (default): plan only
    script/release-screenshots.py --capture       # render pairs + manifest.json
    script/release-screenshots.py --capture --upload
                                                  # overwrite stable assets
    script/release-screenshots.py --update-manifest
                                                  # one-time: point data.ts /
                                                  # screenshots.json / README
                                                  # at the stable tag

Pair identity rule (the whole point): for every surface, the light and
dark captures share the same seed vault, HOME, window size (1600x1000
logical) and SHOT_* env — the ONLY difference is
SHOT_THEME="MindVault Default Light" vs "MindVault Default Dark" (app/src/app.rs shot
hooks; theme names from app/src/themes.rs). `pair_envs()` asserts this
and the unit test pins it, so a ThemeCompare divider never compares
two different app states.

Surfaces: the nine ThemeCompare names (hero, editor, core-plugins,
mcp-log, pdf-export, version-history, terminal, todo-board, todo-card)
plus the extra pairs/singles the site already references (features
gallery views + theme sheet), because bumping IMG to a tag that lacks
them would 404 live images. Anything referenced by the previous tag
that this script cannot recapture (today: canvas — no SHOT_* hook
opens a canvas) is carried forward from the previous release on
--upload and flagged in the manifest; it is never silently dropped
and never passed off as fresh. `--no-carry-forward` disables that
(and will break those URLs — the script says so).

Safety: dry-run is the default and writes nothing, runs no shot
binary and makes no network/gh calls. --upload is the only flag that
talks to GitHub; --update-manifest is the only flag that edits
tracked files. Images stay off git: capture output defaults to
/tmp/mv-release-screenshots.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
WIDTH, HEIGHT = 1600, 1000
SETTLE_MS = "2000"
FIXTURE_MTIME = 1767225600  # 2026-01-01T00:00:00Z, fixed for all files
DEFAULT_REPO = "JaberChowdhury/MindVault"
STABLE_TAG = "website-assets"  # fixed filenames, overwritten per release
LIGHT_THEME = "MindVault Default Light"
DARK_THEME = "MindVault Default Dark"

# name -> extra SHOT_* env (identical for light and dark; SHOT_THEME is
# added by pair_envs). Hooks verified in app/src/app.rs.
PAIRS: dict[str, dict[str, str]] = {
    # The nine website ThemeCompare surfaces.
    "hero": {},
    "editor": {"SHOT_MODE": "live"},
    "core-plugins": {"SHOT_SETTINGS": "core-plugins"},
    "mcp-log": {"SHOT_MCP_LOG": "1"},
    "pdf-export": {"SHOT_PDF_EXPORT": "1"},
    "version-history": {"SHOT_HISTORY": "1"},
    "terminal": {"SHOT_TERMINAL": "1",
                 "SHOT_TERMINAL_CMD": "echo mindvault && ls *.md"},
    "todo-board": {"SHOT_TODO": "board"},
    "todo-card": {"SHOT_TODO": "modal"},
    # Extra pairs the features gallery already references by name
    # (web/src/pages/features.astro `views`): recapture them too, or
    # the IMG bump breaks the gallery.
    "source-mode": {"SHOT_MODE": "source"},
    "reading-mode": {"SHOT_MODE": "reading"},
    "graph": {"SHOT_GRAPH": "global"},
    "dataview": {"SHOT_URI": "mindvault://open?file=Queries.md"},
    "mermaid": {"SHOT_LPW": "1"},
    "calendar": {"SHOT_NAV": "calendar"},
    "search": {"SHOT_SEARCH": "mindvault"},
    "canvas": {"MINDVAULT_OPEN_CANVAS": "{vault}/Board.canvas"},
    "settings": {"SHOT_SETTINGS": "general"},
}

# Theme-sheet singles (web/src/pages/index.astro `themes`): same hero
# scene, one exact SHOT_THEME each. Names are "<Family> Dark|Light"
# per app/src/themes.rs push_family; an unknown name would silently
# fall back, so keep these exact.
THEME_SINGLES: dict[str, dict[str, str]] = {
    "theme-default-dark": {"SHOT_THEME": "MindVault Default Dark"},
    "theme-default-light": {"SHOT_THEME": "MindVault Default Light"},
    "theme-catppuccin": {"SHOT_THEME": "Catppuccin Dark"},
    "theme-tokyo-night": {"SHOT_THEME": "Tokyo Night Dark"},
    "theme-rose-pine": {"SHOT_THEME": "Rosé Pine Dark"},
    "theme-solarized-light": {"SHOT_THEME": "Solarized Light"},
    "theme-glass": {"SHOT_THEME": "MindVault Default Dark Glass",
                    "SHOT_GLASS_OPACITY": "65"},
}

# Referenced by the site/README but with no SHOT_* hook to recapture:
# carried forward from the previous website-assets tag on --upload.
CARRY_FORWARD_KNOWN = []  # canvas recaptured via SHOT_URI

# README gallery (label, pair name); hero line uses hero-dark.
README_GALLERY = [
    ("Editor", "editor"), (".todo board", "todo-board"),
    ("Core plugins", "core-plugins"), ("MCP log", "mcp-log"),
    ("Terminal", "terminal"), ("PDF export", "pdf-export"),
]

SEED: dict[str, str] = {
    "Welcome.md": """\
---
tags: [home, guide]
aliases: [Start Here]
---

# Welcome to MindVault

A **local-first** markdown vault: plain `.md` files in a folder you
own. Start with [[Projects/Alpha|Alpha]], [[Projects/Beta|Beta]] or
today's [[Daily/2026-01-01|daily note]] — every link is a real file.

> [!tip] Your notes, your folder
> No account, no lock-in. Deleting the app leaves the vault untouched.

- [x] Capture release screenshots from the real app
- [x] Light and dark from the identical seed state
- [ ] Ship it

| Surface | Built in |
|---|---|
| Editor | live preview, source, reading |
| Boards | `.todo` kanban files |
| Graph | every wikilink, drawn live |

```mermaid
graph LR
  Welcome --> Alpha
  Welcome --> Beta
  Alpha --> Graph
```
""",
    "Projects/Alpha.md": """\
---
tags: [project, area/work]
status: active
---

# Alpha

The alpha project. Back to [[Welcome]]; see also [[Projects/Beta]]
and [[Queries]]. #project

- [ ] Draft the release notes
- [ ] Review the screenshot pairs
""",
    "Projects/Beta.md": """\
---
tags: [project]
status: paused
---

# Beta

Beta notes with a [[Welcome]] backlink and a #project tag.
Links onward to [[Reference]] and [[Daily/2026-01-01]].
""",
    "Daily/2026-01-01.md": """\
# 2026-01-01

Daily note. Linked from [[Welcome]]; plan in [[Projects/Alpha]].

- [x] Morning pages
- [ ] Screenshot run
""",
    "Queries.md": """\
# Queries

Every project note, live from the vault:

```dataview
TABLE status, file.mtime AS "Updated"
FROM #project
SORT file.name ASC
```

See [[Welcome]] and [[Projects/Alpha]].
""",
    "Reference.md": """\
# Reference

Plain reference note so the explorer tree has depth and breadth.
Linked from [[Projects/Beta]] and [[Welcome]]. #guide
""",
    "Board.canvas": json.dumps({
        "nodes": [
            {"id": "a", "type": "file", "file": "Welcome.md",
             "x": 0, "y": 0, "width": 400, "height": 260},
            {"id": "b", "type": "text", "text": "Ship the screenshots",
             "x": 480, "y": 40, "width": 320, "height": 180},
        ],
        "edges": [{"id": "e1", "fromNode": "a", "toNode": "b"}],
    }, indent=2) + "\n",
}


def seed_hash() -> str:
    h = hashlib.sha256()
    for rel in sorted(SEED):
        h.update(rel.encode())
        h.update(SEED[rel].encode())
    return h.hexdigest()


def write_seed(root: Path) -> tuple[Path, Path]:
    """Deterministic seed vault + throwaway HOME under root.

    Same shape as script/visual-regression.py: HOME carries only
    vault_path, the vault state opens Welcome with folders expanded.
    Fixed contents + mtimes; nothing personal, ever.
    """
    vault = root / "seed-vault"
    home = root / "home"
    for rel, text in SEED.items():
        path = vault / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    cfg = home / ".config" / "mindvault"
    cfg.mkdir(parents=True, exist_ok=True)
    (cfg / "state.json").write_text(json.dumps({"vault_path": str(vault)}))
    mv = vault / ".mindvault"
    mv.mkdir(parents=True, exist_ok=True)
    (mv / "state.json").write_text(json.dumps({
        "active_note": "Welcome.md",
        "open_tabs": ["Welcome.md", "Projects/Alpha.md"],
        "expanded": ["Daily", "Projects"],
    }))
    # Real git history so version-history photographs a diff, not an
    # empty pane. Deterministic identity/dates; best-effort (no git
    # in some CI images -> pane photographs sparse, never fails).
    try:
        genv = {**os.environ, "GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z",
                "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z",
                "HOME": str(home)}
        def git(*args):
            subprocess.run(["git", "-C", str(vault), "-c",
                            "user.name=MindVault Demo", "-c",
                            "user.email=demo@mindvault.invalid", *args],
                           check=True, capture_output=True, env=genv)
        git("init", "-q")
        git("add", "-A")
        git("commit", "-qm", "Seed vault")
        welcome = vault / "Welcome.md"
        welcome.write_text(welcome.read_text().replace(
            "- [ ] Ship it", "- [x] Ship it"))
        git("add", "-A")
        git("commit", "-qm", "Ship it")
    except Exception:
        pass
    for path in sorted(vault.rglob("*")):
        if ".git" not in path.parts:
            os.utime(path, (FIXTURE_MTIME, FIXTURE_MTIME))
    return vault, home


def base_env(home: Path) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("SHOT_")}
    env.update({
        "HOME": str(home), "TZ": "UTC", "LANG": "C.UTF-8",
        # No machine path/user in the terminal screenshot prompt.
        "PS1": "mindvault $ ", "PROMPT_COMMAND": "", "SHELL": "/bin/sh",
        "LC_ALL": "C.UTF-8",
        "SHOT_WIDTH": str(WIDTH), "SHOT_HEIGHT": str(HEIGHT),
        "SHOT_SETTLE_MS": SETTLE_MS,
    })
    icd = Path("/usr/share/vulkan/icd.d/lvp_icd.json")
    if icd.is_file():
        env["VK_ICD_FILENAMES"] = str(icd)
    return env


def pair_envs(name: str, home: Path) -> tuple[dict[str, str], dict[str, str]]:
    """(light, dark) envs for a surface: identical but SHOT_THEME."""
    light = {**base_env(home), **PAIRS[name], "SHOT_THEME": LIGHT_THEME}
    dark = {**base_env(home), **PAIRS[name], "SHOT_THEME": DARK_THEME}
    diff = {k for k in set(light) | set(dark) if light.get(k) != dark.get(k)}
    assert diff == {"SHOT_THEME"}, f"{name}: pair envs differ in {diff}"
    return light, dark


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


def png_dimensions(path: Path) -> tuple[int, int]:
    data = path.read_bytes()[:24]
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path}: not a PNG")
    return struct.unpack(">II", data[16:24])


def convert_webp(png: Path, dest: Path, quality: int) -> str:
    """PNG -> 1600x1000 WebP via cwebp, else PIL, else PNG fallback.

    Returns "webp" or "png" (fallback keeps the PNG beside the
    intended name; callers must not point the site at it).
    """
    cwebp = shutil.which("cwebp")
    if cwebp:
        subprocess.run([cwebp, "-quiet", "-q", str(quality),
                        "-resize", str(WIDTH), str(HEIGHT),
                        str(png), "-o", str(dest)],
                       check=True, capture_output=True, text=True)
        return "webp"
    try:
        from PIL import Image
    except ImportError:
        shutil.copyfile(png, dest.with_suffix(".png"))
        return "png"
    with Image.open(png) as img:
        img = img.convert("RGB")
        if img.size != (WIDTH, HEIGHT):
            img = img.resize((WIDTH, HEIGHT), Image.LANCZOS)
        img.save(dest, "WEBP", quality=quality, method=6)
    return "webp"


def file_entry(path: Path, theme: str | None = None) -> dict:
    entry = {
        "file": path.name,
        "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
        "bytes": path.stat().st_size,
    }
    if path.suffix == ".webp":
        try:
            from PIL import Image
            with Image.open(path) as img:
                entry["width"], entry["height"] = img.size
        except ImportError:
            entry["width"], entry["height"] = WIDTH, HEIGHT
    elif path.suffix == ".png":
        entry["width"], entry["height"] = png_dimensions(path)
    if theme:
        entry["theme"] = theme
    return entry


def capture(shot: Path, out: Path, only: list[str] | None,
            quality: int, jobs: int = 4) -> dict:
    """Render every pair + theme single; write manifest.json in out."""
    out.mkdir(parents=True, exist_ok=True)
    work = out / "_work"
    _vault, home = write_seed(work)
    manifest: dict = {
        "width": WIDTH, "height": HEIGHT, "quality": quality,
        "seed_sha256": seed_hash(),
        "commit": git_head(),
        "app_version": app_version(),
        "pairs": {}, "singles": {}, "carried_forward": [],
    }
    names = only or list(PAIRS)

    def render(label: str, env: dict[str, str]) -> Path:
        # Fresh identical seed per capture: light run must not mutate
        # vault/HOME state the dark run then photographs (todo board,
        # graph, dataview pairs mismatched exactly this way).
        fresh_vault, fresh_home = write_seed(work / label)
        env = {**env, "HOME": str(fresh_home)}
        env = {k: v.replace("{vault}", str(fresh_vault))
               for k, v in env.items()}
        raw = work / f"{label}-raw.png"
        proc = subprocess.run([str(shot), str(raw)], env=env,
                              capture_output=True, text=True, timeout=300)
        if proc.returncode != 0 or not raw.is_file():
            raise RuntimeError(
                f"shot {label} failed rc={proc.returncode}\n"
                f"stdout: {proc.stdout[-500:]}\nstderr: {proc.stderr[-500:]}")
        w, h = png_dimensions(raw)
        if (w, h) not in ((WIDTH, HEIGHT), (WIDTH * 2, HEIGHT * 2)):
            raise RuntimeError(f"shot {label}: got {w}x{h}, want "
                               f"{WIDTH}x{HEIGHT} logical (1x or 2x)")
        dest = out / f"{label}.webp"
        fmt = convert_webp(raw, dest, quality)
        if fmt == "png":
            print(f"  WARNING: no cwebp/PIL; {label} kept as PNG "
                  f"(site needs .webp — install webp or Pillow)")
            dest = dest.with_suffix(".png")
        print(f"  {label}: {dest.name} ({dest.stat().st_size // 1024} KiB)")
        return dest

    # Renders are independent (fresh seed each): run in parallel.
    tasks: list[tuple[str, dict[str, str]]] = []
    for name in names:
        light_env, dark_env = pair_envs(name, home)
        tasks += [(f"{name}-light", light_env), (f"{name}-dark", dark_env)]
    for name, extra in THEME_SINGLES.items():
        if not only or name in only:
            tasks.append((name, {**base_env(home), **extra}))
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, jobs)) as pool:
        rendered = dict(zip([t[0] for t in tasks],
                            pool.map(lambda t: render(*t), tasks)))
    for name in names:
        light, dark = rendered[f"{name}-light"], rendered[f"{name}-dark"]
        manifest["pairs"][name] = {
            "env": PAIRS[name],
            "light": file_entry(light, LIGHT_THEME),
            "dark": file_entry(dark, DARK_THEME),
        }
        # Dark single (<name>.webp): existing non-compare <img> tags
        # (todo-board.webp, todo-card.webp, README) keep working.
        single = out / f"{name}{dark.suffix}"
        shutil.copyfile(dark, single)
        manifest["singles"][name] = file_entry(single, DARK_THEME)
    if "todo-board" in names:  # legacy README name
        alias = out / f"todo{Path(manifest['singles']['todo-board']['file']).suffix}"
        shutil.copyfile(out / manifest["singles"]["todo-board"]["file"], alias)
        manifest["singles"]["todo"] = file_entry(alias, DARK_THEME)
    for name, extra in THEME_SINGLES.items():
        if only and name not in only:
            continue
        manifest["singles"][name] = file_entry(rendered[name],
                                               extra["SHOT_THEME"])
    (out / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    return manifest


def app_version() -> str | None:
    cargo = REPO / "app/Cargo.toml"
    if cargo.is_file():
        m = re.search(r'^version = "([^"]+)"', cargo.read_text(), re.M)
        if m:
            return m.group(1)
    return None


def git_head() -> str | None:
    proc = subprocess.run(["git", "-C", str(REPO), "rev-parse", "HEAD"],
                          capture_output=True, text=True)
    return proc.stdout.strip() or None


def current_tag(repo_root: Path = REPO) -> str | None:
    data = repo_root / "web/src/data.ts"
    if data.is_file():
        m = re.search(r"releases/download/(website-assets(?:-v\d+)?)",
                      data.read_text())
        if m:
            return m.group(1)
    return None


def next_tag(repo_root: Path = REPO) -> str:
    # Stable tag: same URL forever, assets overwritten in place.
    # (Kept name for callers/tests; no longer increments.)
    return STABLE_TAG


def cdn(repo: str, tag: str) -> str:
    return f"https://github.com/{repo}/releases/download/{tag}"


def planned_files(only: list[str] | None) -> list[str]:
    names = only or list(PAIRS)
    files = [f"{n}-{side}.webp" for n in names for side in ("light", "dark")]
    files += [f"{n}.webp" for n in names]
    if "todo-board" in names:
        files.append("todo.webp")
    files += [f"{n}.webp" for n in THEME_SINGLES
              if not only or n in only]
    return sorted(files)


def upload(out: Path, tag: str, repo: str, manifest: dict,
           carry_forward: bool) -> None:
    """gh release create (prerelease) or upload --clobber into it.

    Carried-forward assets (previous tag files we did not recapture,
    e.g. canvas) are downloaded and re-uploaded so the IMG bump
    cannot 404 them; they are recorded in the manifest as such.
    """
    if shutil.which("gh") is None:
        raise RuntimeError("gh CLI not found; install it or upload manually")
    files = sorted(p for p in out.iterdir()
                   if p.is_file() and p.suffix in (".webp", ".png"))
    if carry_forward:
        prev = current_tag()
        if prev == tag:
            # Stable tag already live: assets we did not recapture
            # (canvas) stay in the release untouched by --clobber;
            # record them so manifest stays complete/accurate.
            proc = subprocess.run(
                ["gh", "release", "view", tag, "--repo", repo,
                 "--json", "assets", "--jq", ".assets[].name"],
                capture_output=True, text=True)
            have = {p.name for p in files}
            for name in proc.stdout.split():
                if name.endswith(".webp") and name not in have:
                    manifest["carried_forward"].append(
                        {"file": name, "from_tag": tag,
                         "note": "left in stable release, not recaptured"})
            (out / "manifest.json").write_text(
                json.dumps(manifest, indent=2) + "\n")
        elif prev and prev != tag:
            carried_dir = out / "_carried"
            carried_dir.mkdir(exist_ok=True)
            proc = subprocess.run(
                ["gh", "release", "download", prev, "--repo", repo,
                 "--dir", str(carried_dir), "--pattern", "*.webp"],
                capture_output=True, text=True)
            if proc.returncode != 0:
                print(f"  WARNING: could not download {prev} for "
                      f"carry-forward: {proc.stderr.strip()[-300:]}")
            have = {p.name for p in files}
            for p in sorted(carried_dir.glob("*.webp")):
                if p.name not in have:
                    dest = out / p.name
                    shutil.copyfile(p, dest)
                    files.append(dest)
                    manifest["carried_forward"].append(
                        {**file_entry(dest), "from_tag": prev})
                    print(f"  carried forward (NOT recaptured): {p.name} "
                          f"from {prev}")
            (out / "manifest.json").write_text(
                json.dumps(manifest, indent=2) + "\n")
    files.append(out / "manifest.json")
    exists = subprocess.run(["gh", "release", "view", tag, "--repo", repo],
                            capture_output=True, text=True).returncode == 0
    if exists:
        cmd = ["gh", "release", "upload", tag, "--repo", repo, "--clobber",
               *[str(p) for p in files]]
    else:
        cmd = ["gh", "release", "create", tag, "--repo", repo,
               "--prerelease", "--title", "Website assets (latest screenshots)",
               "--notes", "Latest screenshots for web/ and README "
                          "(not an app release). Stable URLs: fixed "
                          "filenames overwritten on every app release "
                          "by script/release-screenshots.py; "
                          "manifest.json records app version, commit "
                          "and sha256 per file. See "
                          "docs/release-screenshots.md.",
               *[str(p) for p in files]]
    print("  $", " ".join(cmd[:8]), f"... ({len(files)} files)")
    subprocess.run(cmd, check=True)


def rewrite_data_ts(text: str, repo: str, tag: str) -> str:
    # IMG URL and the bare tag mention in its comment alike.
    text = re.sub(r"website-assets(?:-v\d+)?", tag, text)
    if tag not in text:  # IMG line missing/foreign: rewrite it whole
        text = re.sub(r"export const IMG = '[^']*';",
                      f"export const IMG = '{cdn(repo, tag)}';", text)
    return text


def rewrite_readme(text: str, repo: str, tag: str) -> str:
    """Hero + Screenshots gallery -> new CDN tag, captured names only.

    Images stay off git; only URLs change. The gallery table is
    regenerated from README_GALLERY so it can never point at an
    asset this script did not capture (old graph/canvas/dataview
    singles are replaced by captured surfaces).
    """
    base = cdn(repo, tag)
    hero = (f"![MindVault editor with a populated vault]"
            f"({base}/hero-dark.webp)")
    text, n = re.subn(
        r"!\[MindVault editor[^\]]*\]\([^)]*website-assets(?:-v\d+)?/[^)]*\)",
        hero, text, count=1)
    if n == 0:
        raise ValueError("README hero screenshot line not found")
    rows = []
    for i in range(0, len(README_GALLERY), 2):
        pair = README_GALLERY[i:i + 2]
        rows.append("| " + " | ".join(label for label, _ in pair) + " |")
        rows.append("|" + "---|" * len(pair))
        rows.append("| " + " | ".join(
            f"![{label}]({base}/{name}-dark.webp)"
            for label, name in pair) + " |")
    gallery = "## Screenshots\n\n" + "\n".join(rows) + "\n"
    text, n = re.subn(r"## Screenshots\n.*?(?=\nMore on the \[website\])",
                      gallery, text, count=1, flags=re.S)
    if n == 0:
        raise ValueError("README Screenshots section not found")
    return text


def update_manifest(repo_root: Path, tag: str, repo: str,
                    manifest: dict | None) -> list[Path]:
    """Rewrite data.ts IMG, web/src/data/screenshots.json, README.md."""
    changed = []
    data_ts = repo_root / "web/src/data.ts"
    new = rewrite_data_ts(data_ts.read_text(), repo, tag)
    if new != data_ts.read_text():
        data_ts.write_text(new)
        changed.append(data_ts)
    shots = repo_root / "web/src/data/screenshots.json"
    payload = {"tag": tag, "img": cdn(repo, tag),
               "pairs": {n: {"light": f"{n}-light.webp",
                             "dark": f"{n}-dark.webp"}
                         for n in PAIRS},
               "manifest": manifest}
    shots.parent.mkdir(parents=True, exist_ok=True)
    shots.write_text(json.dumps(payload, indent=2) + "\n")
    changed.append(shots)
    readme = repo_root / "README.md"
    new = rewrite_readme(readme.read_text(), repo, tag)
    if new != readme.read_text():
        readme.write_text(new)
        changed.append(readme)
    return changed


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--capture", action="store_true",
                    help="render pairs + manifest.json (needs shot binary)")
    ap.add_argument("--upload", action="store_true",
                    help="gh release create/upload stable website-assets (overwrite) "
                         "(implies --capture if no manifest yet)")
    ap.add_argument("--update-manifest", action="store_true",
                    help="rewrite web/src/data.ts IMG, "
                         "web/src/data/screenshots.json and README.md")
    ap.add_argument("--dry-run", action="store_true",
                    help="plan only; the default when no action flag given")
    ap.add_argument("--tag", help="release tag (default: stable website-assets)")
    ap.add_argument("--out", type=Path,
                    default=Path("/tmp/mv-release-screenshots"))
    ap.add_argument("--shot-bin")
    ap.add_argument("--only", help="comma-separated surface names")
    ap.add_argument("--quality", type=int, default=72)
    ap.add_argument("--jobs", type=int, default=4,
                    help="parallel shot renders (default 4)")
    ap.add_argument("--repo", default=DEFAULT_REPO)
    ap.add_argument("--no-carry-forward", action="store_true",
                    help="do not carry previous-tag assets we cannot "
                         "recapture (canvas) — their URLs will 404")
    args = ap.parse_args(argv)

    only = args.only.split(",") if args.only else None
    if only:
        unknown = [n for n in only if n not in PAIRS and n not in THEME_SINGLES]
        if unknown:
            ap.error(f"unknown surfaces: {unknown}")
    tag = args.tag or next_tag()
    if not re.fullmatch(r"website-assets(?:-v\d+)?", tag):
        ap.error(f"--tag must be website-assets[-vN], got {tag!r}")
    dry = args.dry_run or not (args.capture or args.upload
                               or args.update_manifest)

    print(f"tag: {tag} (current: {current_tag()})  CDN: {cdn(args.repo, tag)}")
    print(f"seed vault: {len(SEED)} files, sha256 {seed_hash()[:12]}…, "
          f"window {WIDTH}x{HEIGHT}, settle {SETTLE_MS}ms")
    for name in (only or list(PAIRS)):
        if name in PAIRS:
            print(f"  pair {name}: env={PAIRS[name] or '{}'} "
                  f"SHOT_THEME={LIGHT_THEME!r} | {DARK_THEME!r} "
                  f"-> {name}-light.webp + {name}-dark.webp")
    for name, extra in THEME_SINGLES.items():
        if not only or name in only:
            print(f"  single {name}: SHOT_THEME={extra['SHOT_THEME']!r}")
    print(f"files: {len(planned_files(only))} webp + manifest.json "
          f"-> {args.out} (off git)")
    if not args.no_carry_forward:
        print(f"carry-forward on --upload: previous-tag assets not "
              f"recaptured (known: {', '.join(CARRY_FORWARD_KNOWN)})")
    if dry:
        print("dry-run: nothing captured, uploaded or rewritten. "
              "Add --capture / --upload / --update-manifest to act.")
        return 0

    manifest = None
    manifest_path = args.out / "manifest.json"
    if args.capture or (args.upload and not manifest_path.is_file()):
        shot = find_shot_bin(args.shot_bin)
        if shot is None:
            print("shot binary not found; build it first:\n"
                  "  cargo build -p markdown-editor --example shot --locked",
                  file=sys.stderr)
            return 2
        print(f"capturing with {shot} …")
        manifest = capture(shot, args.out, only, args.quality, args.jobs)
        manifest["tag"] = tag
        manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")
    elif manifest_path.is_file():
        manifest = json.loads(manifest_path.read_text())

    if args.upload:
        if manifest is None:
            print("no manifest to upload; run --capture first",
                  file=sys.stderr)
            return 2
        pngs = [p.name for p in args.out.glob("*.png")]
        if pngs:
            print(f"refusing to upload PNG fallbacks {pngs}: install "
                  f"cwebp or Pillow and recapture", file=sys.stderr)
            return 2
        upload(args.out, tag, args.repo, manifest,
               carry_forward=not args.no_carry_forward)
        print(f"uploaded to {tag} (prerelease) on {args.repo}")
    if args.update_manifest:
        changed = update_manifest(REPO, tag, args.repo, manifest)
        for path in changed:
            print(f"rewrote {path.relative_to(REPO)}")
        print("review the diff, verify every CDN URL returns 200, "
              "then commit (images stay off git).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
