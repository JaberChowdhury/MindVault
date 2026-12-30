# MindVault

**A fast, private home for your Markdown notes — with the tools you usually install as plugins already built in.**
Your notes are plain files in a folder you own: no account, no lock-in, works offline.

[![Release](https://img.shields.io/github/v/release/JaberChowdhury/MindVault)](https://github.com/JaberChowdhury/MindVault/releases)
[![CI](https://github.com/JaberChowdhury/MindVault/actions/workflows/ci.yml/badge.svg)](https://github.com/JaberChowdhury/MindVault/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20Windows-lightgrey)

![MindVault editor with a populated vault](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/hero-dark.webp)

MindVault is new and actively developed for Linux and Windows. Keep a backup of important vaults.

## Who it's for

For people who keep notes as plain Markdown files and want the familiar
vault workflow without an account, or hunting plugins for the basics —
live tables, boards, graph, canvas, terminal and version history are
built in.

Good to know: MindVault is available for Linux and Windows; Mac and
mobile versions are not available yet, and there is no cloud service —
sync over your own Wi-Fi, or use any folder sync you already trust.
Windows may show a one-time "unknown publisher" warning during
installation while code signing is being arranged.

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

Prefer a direct download? Get the latest release for Linux or Windows from
[GitHub Releases](https://github.com/JaberChowdhury/MindVault/releases).

MindVault offers updates in the app and restarts only when you say so.

## Why MindVault

The tools people usually add to Obsidian — live tables, boards, tasks,
calendar, canvas, drawings, version history — are built into MindVault
and work with your existing vault. AI assistants and scripts can
connect too, only with your permission.

## Performance

In our side-by-side test, MindVault used about a quarter of Obsidian's
memory and opened faster at every vault size.

| Vault | Launch | Memory after launch | Idle |
|---|---|---|---|
| 238 notes | **1.1 s** vs 1.8 s | **86 MB** vs 331 MB | **81 MB** vs 305 MB |
| 1,000 notes | **1.3 s** vs 2.6 s | **90 MB** vs 366 MB | **84 MB** vs 321 MB |
| 10,000 notes | **1.6 s** vs 7.2 s | **141 MB** vs 610 MB | **143 MB** vs 440 MB |

Sample vaults on one laptop; full method in [docs/benchmarks.md](docs/benchmarks.md).

## No account. No subscription. Open formats.

**MindVault will never ask you to sign up, sign in, or pay a subscription
to use your own notes.** There is no account system, no telemetry by
default, and no server your vault depends on — it works fully offline.

Your data stays in open formats you can take anywhere:

- Notes are plain **Markdown** files.
- Notes, boards, canvases and drawings all stay in open formats other tools can read.
- Import from Obsidian, Notion, Evernote, Bear, Roam, Keep, or Zotero;
  export to PDF, HTML, DOCX/ODT, or a whole static site — no lock-in in
  either direction.
- Sync is your choice: git, Syncthing, iCloud, Dropbox, a USB stick.
  MindVault watches the folder and handles external edits safely.

Delete the app and your vault folder is untouched, readable by any Markdown tool.

## Screenshots

| Editor | .todo board |
|---|---|
| ![Editor](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/editor-dark.webp) | ![.todo board](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/todo-board-dark.webp) |
| Built-in tools | Assistant activity log |
|---|---|
| ![Built-in tools](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/core-plugins-dark.webp) | ![Assistant activity log](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/mcp-log-dark.webp) |
| Terminal | PDF export |
|---|---|
| ![Terminal](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/terminal-dark.webp) | ![PDF export](https://github.com/JaberChowdhury/MindVault/releases/download/website-assets/pdf-export-dark.webp) |

More on the [website](https://jaberchowdhury.github.io/MindVault/).

## Features

**Editor & writing**
- Live preview / source / reading view (`Ctrl+E`), typewriter & focus mode, readable line length
- Maths, footnotes, callouts, comments, highlights and diagrams
- Folding, offline spellcheck, multi-cursor and block drag
- Smart lists, auto-pair, paste from the web as Markdown, emoji and slash insert
- Tables you can sort, align and calculate in

**Navigation & organisation**
- Pinned/stacked/grouped tabs with overflow handling, split panes, named workspaces
- Quick switcher, command palette and rebindable shortcuts
- Fast search across notes and PDFs, bookmarks and hover previews
- Drag to organise, with links updated for you; properties and tags
- Backlinks/outgoing/unlinked mentions, orphan & broken-link reports, vault statistics

**Knowledge tools**
- Graph and local graph showing how ideas connect
- Canvas and drawings, compatible with your existing vault
- Live tables, boards, tasks, calendar and daily notes
- Templates for repeated notes
- Slides/present mode, mind maps, native chart blocks

**Viewers, import & export**
- Read PDFs in the app, view photos, play audio and video
- Save web pages to your vault with one click
- Importers: Obsidian vaults, Notion, Evernote, Bear, Roam, Keep, Zotero, plain markdown
- Export polished PDFs that stay sharp at any zoom, Word documents,
  web pages and a whole website

**Platform**
- More than 90 themes; settings apply instantly
- Version history, automatic recovery copies and safe handling of external edits
- Built-in terminal; AI assistants and scripts connect only with your permission
- Tested with vaults of 10,000 notes

## Examples

Link notes and add properties:

```markdown
---
title: Project Apollo
status: active
tags: [space, research]
due: 2026-12-30
---

See [[Apollo Overview|the overview]], [[Notes#Section]], and ![[diagram.png]].
```

Build live tables from your notes:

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

Plan with boards and tasks:

```markdown
## To do
- [ ] Write README
## Doing
- [ ] Cut the release
## Done
- [x] Glass theme audit
```

Callouts and diagrams render in place:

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
mindvault export "Apollo" --format pdf   # PDF export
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

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) to get involved, and [docs/](docs/README.md) for user guides.

## Repository layout

- `app/` — the desktop app (package `markdown-editor`), CLI and MCP server
- `crates/` — editor, markdown, theme and feature crates, plus the vendored
  Bezel UI framework crates the app is built on
- `web/` — the website
- `context/` — design notes, audits and the Obsidian-parity roadmap
- `temp_vault/` — sample vault used for rendering tests
- `mobile/` — experimental, not released
- `packaging/`, `script/` — installers, release and maintenance scripts

## License

[MIT](LICENSE)
