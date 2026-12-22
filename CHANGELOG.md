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

### Features

- **wave14:** i18n framework + locales, About updates/changelog (`53bcdbb`)

### Bug fixes

- **release:** publish partial releases, idempotent upsert, .deb packaging (`2baa3ba`)
- **linux:** present app_id=mindvault so dock icon groups/running-dot works (`369fea6`)
- **modal:** unify modal shell, opaque cards, topbar close X (`7a576c3`)

### Documentation

- **wave14:** user guide, shortcut reference, help index; README 224/242 + v0.0.2 upcoming; Help dialog links to docs (`7b2a89b`)
- **wave14:** dedupe roadmap README line (`a6bee60`)

### Other changes

- wave14: visual regression goldens+CI, L0/L1 bench gate, footprint measured (`853def2`)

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
