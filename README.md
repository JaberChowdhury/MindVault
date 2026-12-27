# MindVault

**A local-first markdown vault that aims to be a better Obsidian — native, fast, and yours.**
Written in Rust with a GPU-rendered GPUI/Bezel interface. Your notes are plain `.md` files in a folder you own: no account, no lock-in, works offline.

[![Release](https://img.shields.io/github/v/release/JaberChowdhury/MindVault)](https://github.com/JaberChowdhury/MindVault/releases)
[![CI](https://github.com/JaberChowdhury/MindVault/actions/workflows/ci.yml/badge.svg)](https://github.com/JaberChowdhury/MindVault/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20Windows-lightgrey)

![MindVault editor with a populated vault](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/hero-dark.webp)

> **Status:** v0.0.8 — patch on the v0.0.4 final wrap-up release: Live Preview editor, `.todo` boards,
> built-in plugin ribbon, Settings redesign, graph parity, zoom to 500%, developer
> overlay, MCP full app control (55 tools), memory/FPS/bundle optimisation (Wave 16). 236 of 242 Obsidian-parity
> roadmap items done ([roadmap](context/obsidian-parity-roadmap.md)); remaining items
> are native mobile, signed packaging and multi-window shared model.
> Early but usable daily — expect rough edges, and keep backups of important vaults.

## Who it is for, honestly

For people who keep notes as plain markdown files and want Obsidian's
workflow without Electron, an account, or hunting community plugins for
the basics — Dataview, Kanban (`.todo` boards), graph, canvas, terminal,
version history and more are built in. It is the author's daily driver.

Limitations, plainly: early software (v0.0.x) with rough edges; releases
are **Linux + Windows only and unsigned** (SmartScreen may warn); no
mobile app and no cloud sync (LAN sync only); the plugin ecosystem is
young compared with Obsidian's thousands of community plugins; macOS
builds from source but has no release archive yet. Keep backups.

![MindVault demo](assets/demo.gif)

## Install

**Linux**

```sh
curl -fsSL https://raw.githubusercontent.com/JaberChowdhury/MindVault/main/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/JaberChowdhury/MindVault/main/install.ps1 | iex
```

Prebuilt releases: **Linux x86_64 and Windows x86_64 only** (Linux
`.tar.gz` / `.deb` / AppImage / `.rpm`; Windows `.zip` + per-user
`setup.exe`). **macOS and Android are not currently released** — no
archive/APK is published for them, and there is no Flatpak bundle.
The installer detects your OS/architecture, downloads the latest
release (built from `main` only), verifies it against the release's
`SHA256SUMS`, and installs the app with its icon/entry: Linux to
`~/.local/lib/mindvault` (symlinks in `~/.local/bin`, desktop entry +
icon in `~/.local/share`), Windows to
`%LOCALAPPDATA%\Programs\MindVault` with a Start Menu shortcut.
Builds are currently unsigned (Windows SmartScreen may warn once);
see [docs/signing.md](docs/signing.md).
Pin a version with `MINDVAULT_VERSION=v0.0.1`, or preview what the installer
would do with `MINDVAULT_DRY_RUN=1`. Prefer manual downloads? Grab an archive
from [GitHub Releases](https://github.com/JaberChowdhury/MindVault/releases).

**Verify a manual download:** each release publishes `SHA256SUMS`. Put it
beside the archive and run `sha256sum -c SHA256SUMS` (Linux) or compare
`Get-FileHash <file> -Algorithm SHA256` against the matching line
(Windows PowerShell). The one-line installers do this for you.

**Auto-update:** MindVault checks GitHub Releases and shows an update option in-app —
click to download, it verifies, installs, and restarts for you (Zed-style). Stable
releases are built from `main` only.

## Why MindVault

Obsidian's most-loved community plugins are **built in**, not bolted on: Dataview,
Excalidraw, Templater, Tasks, Kanban, Calendar, Advanced Tables, Omnisearch-style
ranked search, Git, Linter, QuickAdd-style capture, Iconize, Commander — native Rust,
format-compatible with your existing vault. Plus a capability-gated plugin runtime,
an MCP server, and a headless CLI for automation.

## Benchmarks, honestly

MindVault v0.0.8 vs Obsidian 1.16.2 on the author's laptop (Intel i5-1240P,
15 GiB RAM, CachyOS), 2026-12-26. Same seeded synthetic vaults for both apps,
fresh profile and fresh vault copy every rep, default settings, no community
plugins in either app; medians of 5 launches. Memory is PSS summed over the
process tree. In this test MindVault used **about 4× less memory** after
launch — one machine, synthetic vaults, your mileage will vary.

| Seeded vault | Launch → CPU-quiet* | Memory after launch | Idle 60 s |
|---|---|---|---|
| 238 notes | **1.1 s** vs 1.8 s | **86 MiB** vs 331 MiB | **81 MiB** vs 305 MiB |
| 1,000 notes | **1.3 s** vs 2.6 s | **90 MiB** vs 366 MiB | **84 MiB** vs 321 MiB |
| 10,000 notes | **1.6 s** vs 7.2 s | **141 MiB** vs 610 MiB | **143 MiB** vs 440 MiB |

\* Time until process CPU stayed below 0.15 of one core for 2 s (start of the
quiet window) — a proxy for interactive + indexed, not first frame. Obsidian
ran headless with GPU disabled so no window disturbed the desktop, which if
anything favours Obsidian's memory. Typing latency/FPS and Obsidian in-app
search/graph were not measured. Full method, raw reps, CLI numbers and
caveats: [docs/benchmarks.md](docs/benchmarks.md).

## No account. No subscription. Open formats.

**MindVault will never ask you to sign up, sign in, or pay a subscription
to use your own notes.** There is no account system, no telemetry by
default, and no server your vault depends on — it works fully offline.

Your data stays in open formats you can take anywhere:

- Notes are plain **markdown** (`.md`) with YAML frontmatter.
- Boards are **JSON Canvas** (`.canvas`); databases are `.base`-compatible;
  drawings are `.excalidraw.md`.
- Import from Obsidian, Notion, Evernote, Bear, Roam, Keep, or Zotero;
  export to PDF, HTML, DOCX/ODT, or a whole static site — no lock-in in
  either direction.
- Sync is your choice: git, Syncthing, iCloud, Dropbox, a USB stick.
  MindVault watches the folder and handles external edits safely.

Delete the app and your vault folder is untouched, readable by any
markdown tool. That's the deal, loudly.

## Screenshots

| Editor | .todo board |
|---|---|
| ![Editor](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/editor-dark.webp) | ![.todo board](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/todo-board-dark.webp) |
| Core plugins | MCP log |
|---|---|
| ![Core plugins](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/core-plugins-dark.webp) | ![MCP log](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/mcp-log-dark.webp) |
| Terminal | PDF export |
|---|---|
| ![Terminal](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/terminal-dark.webp) | ![PDF export](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/pdf-export-dark.webp) |

More on the [website](https://mindvault-note.vercel.app).

## Features

**Editor & writing**
- Live preview / source / reading view (`Ctrl+E`), typewriter & focus mode, readable line length
- Math (native TeX subset), footnotes, callouts, comments, highlights, safe HTML, Mermaid diagrams
- Folding, indent guides, vim mode, offline spellcheck, multi-cursor, block drag
- Smart lists, auto-pair, HTML→markdown paste, RTL/IME grapheme handling, emoji & slash insert
- Advanced tables: sort, align, CSV, formulas-lite

**Navigation & organisation**
- Pinned/stacked/grouped tabs with overflow handling, split panes, named workspaces
- Quick switcher (fuzzy, headings, aliases, recents), command palette, rebindable Obsidian hotkeys
- Vault-wide search & replace (BM25 ranking, operators, PDF text), bookmarks, hover previews
- Explorer drag-move with link rewriting, multi-select, folder notes, properties & tag rename/merge
- Backlinks/outgoing/unlinked mentions, orphan & broken-link reports, vault statistics

**Knowledge tools**
- Iconic graph + local graph with relations panel
- Canvas (`.canvas` compatible), Excalidraw (`.excalidraw.md` compatible, SVG/PNG export)
- Dataview DQL, Bases (`.base` table/cards/list), Kanban boards, Tasks, calendar & periodic notes
- Templates + Templater-compatible scripting (system commands gated off by default)
- Slides/present mode, mind maps, native chart blocks

**Viewers, import & export**
- In-app PDF viewer (search, thumbnails, page embeds), image viewer (EXIF), audio/video, recorder
- Web reader-mode with clip-to-note and link preview cards
- Importers: Obsidian vaults, Notion, Evernote, Bear, Roam, Keep, Zotero, plain markdown
- Export: **vector PDF** (Mermaid diagrams stay crisp and selectable, not pixelated),
  HTML, whole-vault static site, DOCX/ODT via pandoc, print, copy-as

**Platform**
- 90+ themes including glassmorphic variants with audited contrast; settings write through instantly
- Git panel + version history diffs, recovery snapshots, atomic saves, file-watcher conflict handling
- Integrated PTY terminal, plugin registry, secrets keychain, MCP server (off by default), CLI
- Stress-tested: 10k-note vaults, hostile/corrupt files, memory soak with flat RSS

**In progress (honest status):** code signing (unsigned for now — see
[docs/signing.md](docs/signing.md)), internationalisation, visual regression
tests, and published battery/memory numbers. Releases are Windows + Linux
only; macOS/Android builds and Flatpak are not currently released.

## Examples

Wikilinks, embeds, and frontmatter properties just work:

```markdown
---
title: Project Apollo
status: active
tags: [space, research]
due: 2026-12-30
---

See [[Apollo Overview|the overview]], [[Notes#Section]], and ![[diagram.png]].
```

Query your vault with Dataview:

````markdown
```dataview
TABLE status, due FROM #space WHERE status = "active" SORT due ASC
```
````

Track tasks anywhere:

```markdown
- [ ] Ship v0.0.2 📅 2026-12-30 ⏫
- [x] Approve the app icon ✅ 2026-12-22
```

Kanban boards are plain markdown:

```markdown
## To do
- [ ] Write README
## Doing
- [ ] Cut the release
## Done
- [x] Glass theme audit
```

Callouts and Mermaid render natively (and export as vectors):

````markdown
> [!tip] Local-first
> Your vault is a folder. Sync it however you like.

```mermaid
graph LR
  Idea --> Note --> Graph --> Insight
```
````

Automate from the terminal:

```sh
mindvault search "apollo"        # full-text search
mindvault daily                  # open/create today's note
mindvault capture "idea…"        # quick capture
mindvault export "Apollo" --format pdf   # vector PDF export
```

## Keyboard shortcuts

`Ctrl` is `Cmd` on macOS. All bindings are rebindable in Settings → Hotkeys.

| Chord | Action |
| --- | --- |
| `Ctrl+O` | Quick switcher |
| `Ctrl+P` | Command palette |
| `Ctrl+E` | Toggle reading view |
| `Ctrl+Shift+F` | Vault search |
| `Ctrl+N` / `Ctrl+Shift+N` | New note / new tab |
| `Ctrl+1`–`Ctrl+9` | Jump to tab |
| `Ctrl+,` | Settings |
| `Ctrl+S` | Save (autosave is on by default) |
| `F1` | Help / all shortcuts |

Full reference: [docs/keyboard-shortcuts.md](docs/keyboard-shortcuts.md).
New here? Start with the [user guide](docs/user-guide.md) or
[migrating from Obsidian](docs/migration-from-obsidian.md);
every guide is indexed in [docs/README.md](docs/README.md).

## Build from source

Requires Rust 1.90+ (see `rust-toolchain.toml`).

```sh
git clone https://github.com/JaberChowdhury/MindVault.git
cd MindVault
cargo run --release -p markdown-editor
```

Headless screenshot (no compositor needed):

```sh
cargo run -p markdown-editor --example shot -- /tmp/mindvault.png
```

## Roadmap & contributing

Progress lives in [`context/obsidian-parity-roadmap.md`](context/obsidian-parity-roadmap.md)
(236/242 Wave 15 close) with the wave plan in
[`context/waves-plan.md`](context/waves-plan.md). User documentation lives in
[`docs/`](docs/README.md).
`main` is the stable branch; releases are cut from `main` only.
See [CONTRIBUTING.md](CONTRIBUTING.md) before sending changes — strict lints, no `unwrap`
in app code, screenshot-verified UI.

## Repository layout

- `app/` — the desktop app (package `markdown-editor`), CLI and MCP server
- `crates/` — editor, markdown, theme and feature crates, plus the vendored
  Bezel UI framework crates the app is built on
- `web/` — the Astro website (deployed separately; screenshots are served
  from a GitHub Release CDN, not stored in git)
- `context/` — design notes, audits and the Obsidian-parity roadmap
- `temp_vault/` — the author's showcase note used to eyeball rendering
  (kept in-repo on purpose; it is a rendering fixture, not sample data
  to edit casually)
- `mobile/` — a parked mobile experiment; not built or released
  (Android was removed from CI and releases)
- `packaging/`, `script/` — installers, release and maintenance scripts

## License

[MIT](LICENSE)
