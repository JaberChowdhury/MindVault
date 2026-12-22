# MindVault user guide

MindVault is a local-first markdown vault: a native Rust/GPUI app that
aims to be a better Obsidian. **No account, no subscription, no lock-in.**
Your vault is a folder of plain `.md` files (plus open formats like
`.canvas` and `.base`) that you own. MindVault works fully offline, and
if you ever stop using it, your notes are still just files — open them in
anything.

New here? This guide covers the essentials. For depth, see the
[help index](README.md); for keys, the
[keyboard shortcut reference](keyboard-shortcuts.md); coming from
Obsidian, start with [Migrating from Obsidian](migration-from-obsidian.md).

## Install

Linux / macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/JaberChowdhury/MindVault/main/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/JaberChowdhury/MindVault/main/install.ps1 | iex
```

The installer detects your OS/architecture, downloads the latest release,
and verifies its SHA-256 checksum before installing. Pin a version with
`MINDVAULT_VERSION=v0.0.1`, or preview with `MINDVAULT_DRY_RUN=1`.
Manual downloads live on
[GitHub Releases](https://github.com/JaberChowdhury/MindVault/releases).
After that, MindVault checks for updates in-app: when one is available you
click to download, it verifies, installs, and restarts for you.

## Your first vault

A **vault** is just a folder. Point MindVault at an existing folder of
markdown (an Obsidian vault works as-is) or start with an empty one.
MindVault keeps its own state in `<vault>/.mindvault/` and never rewrites
your notes behind your back: saves are atomic, deletes go to trash, and
external edits (another editor, a sync tool, `git pull`) are picked up by
the file watcher, with a conflict prompt if you have unsaved changes to
the same note.

The window has four zones:

- **Ribbon** (far left): one-click entry points — files, search, graph,
  daily note, canvas, terminal, settings, help.
- **Left sidebar**: file explorer, search, bookmarks, tags.
- **Editor** (centre): tabs and split panes. Tabs can be pinned, stacked,
  and grouped; layouts can be saved as named workspaces.
- **Right sidebar**: backlinks, outline, properties, local graph,
  related notes.

Almost everything is also a command: `Ctrl+P` opens the command palette
(`Cmd` on macOS), `Ctrl+O` the quick switcher for jumping to (or
creating) notes and headings.

## Writing

Three view modes per tab, toggled with `Ctrl+E` (reading) and
`Ctrl+Shift+E` (source):

- **Live preview** — markdown renders in place as you type.
- **Source** — the raw markdown, nothing hidden.
- **Reading view** — rendered, read-only.

The dialect is Obsidian-flavoured markdown, so existing notes render as
expected:

```markdown
---
title: Project Apollo
status: active
tags: [space, research]
due: 2026-12-30
---

See [[Apollo Overview|the overview]], [[Notes#Section]], and ![[diagram.png]].

> [!tip] Local-first
> Your vault is a folder. Sync it however you like.

- [ ] Ship the release 📅 2026-12-22 ⏫
```

Frontmatter becomes editable **properties**; wikilinks, embeds, tags,
callouts, highlights, comments (`%%like this%%`), footnotes, math, and
Mermaid diagrams all render natively. See
[Callouts & HTML](callouts-html.md) for the exact spellings. Autosave is
on by default (`Ctrl+S` still works), with recovery snapshots and a trash
if something goes wrong. Optional extras: vim mode ([docs](vim.md)),
offline spellcheck, typewriter/focus mode (`Ctrl+Shift+Y`), multi-cursor,
and block drag ([docs](blocks-drag-multicursor.md)).

## Organising and finding

- **Explorer**: drag to move (links are rewritten for you), multi-select,
  folder notes, per-file icons.
- **Search** (`Ctrl+Shift+F`): ranked full-text search with Obsidian
  operators (`path:`, `tag:`, `task-todo:`, `/regex/`, `[property:value]`,
  negation, OR) over notes and PDF text — see [Search](search.md).
- **Graph** (`Ctrl+G`): the whole vault as a link graph, plus a local
  graph around the active note. Backlinks, outgoing links, unlinked
  mentions, and orphan/broken-link reports live in the right sidebar —
  see [Link intelligence](link-intelligence.md).
- **Bookmarks** for notes, headings, blocks, searches, and folders, in
  groups — see [Bookmarks](bookmarks.md).
- **Daily & periodic notes**, calendar, quick capture (`Ctrl+Shift+Q`),
  and templates including Templater-compatible scripting — see
  [Templates](templates.md).

## Built-in power tools

The Obsidian community plugins people rely on are native features here,
format-compatible with your existing vault — no plugin install needed:

- **Dataview** — query notes by properties and tags:

  ````markdown
  ```dataview
  TABLE status, due FROM #space WHERE status = "active" SORT due ASC
  ```
  ````

- **Bases** — `.base` table/cards/list views over note properties.
- **Kanban** — boards are plain markdown (`## To do` columns of tasks).
- **Tasks** — due dates, priorities, and recurrence in any note, with a
  vault-wide task view.
- **Canvas & Excalidraw** — `.canvas` boards and `.excalidraw.md`
  drawings, editable in-app, exportable to SVG/PNG.
- **Slides/present mode**, mind maps, native chart blocks, advanced
  tables (sort, align, CSV, formulas-lite).
- **Git** — status badges, commit, branch switching, stash, history
  diffs, blame, and a time-machine scrub through a note's history.
- **Local AI** — related-notes and tag suggestions computed entirely
  on-device; no cloud, no account — see [Local AI](local-ai.md).
- **Terminal** (``Ctrl+` ``), **web reader** with clip-to-note, and an
  in-app **PDF viewer** (search, thumbnails, page embeds) — see
  [PDF](pdf.md).

Plugins still exist for everything else, in a capability-gated sandbox
that is disabled by default — see [Plugins](plugins.md).

## Import, export, publish

- **Import**: Obsidian vaults (in place, plus settings/hotkeys via
  Settings → Migration), Notion, Evernote, Bear, Roam, Keep, Zotero, and
  plain markdown folders.
- **Export**: vector PDF (Mermaid stays crisp and selectable), HTML,
  DOCX/ODT via pandoc, print, and copy-as. Batch folder/vault export and
  book mode included.
- **Publish**: export the vault (or a folder/selection) as a static site
  with graph, search, and backlinks, deployable anywhere — see
  [Publish & URI scheme](publish-uri.md). `mindvault://` URIs let other
  apps open, create, and search notes.

## Appearance and settings

90+ built-in themes including glassmorphic variants, plus your own theme
files and CSS-snippet equivalents, all live-reloading — see
[Themes](themes.md) and [Fonts](fonts.md). Settings (`Ctrl+,`) write
through instantly: what you toggle is what you get, no Apply button.
Hotkeys are fully rebindable (Settings → Hotkeys); see the
[shortcut reference](keyboard-shortcuts.md).

## Automation: CLI and MCP

The `mindvault` command-line tool works on the same vault, headless:

```sh
mindvault search "apollo"                          # ranked full-text search
mindvault daily                                    # today's daily note
mindvault capture "- [ ] call Sam" --heading Inbox # quick capture
mindvault export "Release plan" --format pdf       # vector PDF export
mindvault list --tag project --json | jq -r '.[].path'
```

Run `mindvault --help` (or `mindvault <command> --help`) for the full
surface. An MCP server (`mindvault-mcp <vault>`, off by default) exposes
search/read/create/update to AI tools — see [MCP](mcp.md).

## Data safety

Your notes are plain files, and MindVault treats them that way: atomic
saves, recovery snapshots, trash instead of hard deletes, conflict
detection for external edits, and a markdown round-trip fuzz harness in
CI so parse/serialize never eats your text. Back up the folder however
you like — git, a sync folder, a USB stick — MindVault does not care,
because there is no server and no account to lose.

## Getting help

- `F1` or the ribbon **Help** button: in-app shortcut list, with links
  back to these docs.
- [Help index](README.md): every guide in `docs/`.
- [GitHub issues](https://github.com/JaberChowdhury/MindVault/issues):
  bugs and feature requests. Settings → About has a "copy diagnostics"
  button that gathers version/log details (local only; nothing is sent
  unless you paste it).
