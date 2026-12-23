# Changelog

All notable changes to MindVault are documented here. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and MindVault versions follow [Semantic Versioning](https://semver.org/).
This file is embedded in the app: Settings → About → Changelog
shows exactly what is written here. Sections are auto-generated
from git history by `script/changelog.py` (all changes since the
previous release tag); the release workflow publishes the same
generated notes as the GitHub Release body, and the in-app update
banner shows them under "What's new".

## [Unreleased]

## [0.0.3] - 2026-12-23

### Features

- **wave15:** AppImage, rpm, Flatpak bundle, Windows installer (non-blocking) (`eea8a18`)
- **wave15:** settings in own window + window frame style (`3a304b8`)

### Chores

- **release:** v0.0.3 wave15 (236/242) (`1ac3969`)

### Other changes

- bench(wave15): footprint harness + Obsidian comparison protocol, VM debug numbers (`1376fa1`)

## [0.0.2] - 2026-12-23

### Features

- **wave14:** i18n framework + locales, About updates/changelog (`53bcdbb`)
- **cli:** mindvault open + bare mindvault launch/focus the GUI (`3bf4619`)
- **changelog:** auto-generated release notes since last release (`9d6420c`)
- **wave14-left:** global tasks view, graph label wrap, system accent, custom icon, startup breakdown, a11y shot route (`7294f20`)
- **wave14:** UI polish 2nd pass — tokens, tab stops, palette Category: Title, accent floor, diff search/expand/copy-hash (`dd1a75e`)

### Bug fixes

- **release:** publish partial releases, idempotent upsert, .deb packaging (`2baa3ba`)
- **linux:** present app_id=mindvault so dock icon groups/running-dot works (`369fea6`)
- **links:** scan mentions past multibyte text without panicking (`07cc3a5`)
- **modal:** unify modal shell, opaque cards, topbar close X (`7a576c3`)
- **modal:** close_button double id (`dae1248`)
- **modal:** drop unused shell imports (`890e4a2`)
- **modal:** no stack gap seams in card shell (`89f84bc`)
- **icon:** install PNG icon at all hicolor sizes (`1485de0`)
- **icon:** Zed-style absolute Icon path + TryExec in desktop entry (`5bb9b2d`)
- **cli:** await open_window task; serialize single-instance tests (`35579e9`)
- **icon:** desktop_entry exec quoting type error (`8cf68f5`)
- **whichkey:** stop Ctrl hint panel sticking/retriggering (`ca9b22c`)
- **panels:** primary ink for side-panel rows, sidebar tone step, related layout (`8e06abd`)
- **explorer:** folder rename via context menu and F2 (`8215d09`)
- **editor:** stacked column fills pane, readable column centres (`a719302`)
- **explorer:** folder rename borrow + unused mut (`beb7765`)
- **commands:** close whichkey test fn, restore palette test attr (`e29dc29`)

### Documentation

- **wave14:** user guide, shortcut reference, help index; README 224/242 + v0.0.2 upcoming; Help dialog links to docs (`7b2a89b`)
- **wave14:** dedupe roadmap README line (`a6bee60`)
- README v0.0.2 status (`f972e34`)
- **changelog:** regen v0.0.2 incl folder rename (`4717ca2`)
- **changelog:** regenerate 0.0.2 notes (`50e5392`)

### Other changes

- wave14: visual regression goldens+CI, L0/L1 bench gate, footprint measured (`853def2`)
- release: v0.0.2 (version bump, changelog, README 235/242) (`a68286c`)

## [0.0.1] - 2026-12-22

### Added

- First release: Obsidian-style markdown vault in Rust/GPUI —
  live-preview editor, graph, canvas, daily/periodic notes,
  templates, Dataview-style queries, Kanban, tasks, calendar,
  Excalidraw-style drawings, slides, bases, publish/export,
  git integration, sandboxed JS plugins with an Obsidian
  compatibility subset, MCP server, and CLI.
- Zed-style auto-update: checks GitHub Releases, downloads only
  after a click, verifies SHA256SUMS, swaps binaries and
  restarts.
- One-line installers for Linux, macOS and Windows.
