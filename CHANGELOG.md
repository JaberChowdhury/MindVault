# Changelog

All notable changes to MindVault are documented here. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and MindVault versions follow [Semantic Versioning](https://semver.org/).
This file is embedded in the app: Settings → About → Changelog
shows exactly what is written here, so release notes are edited
here first and tagged from `main`.

## [Unreleased]

### Added

- Internationalisation: interface language setting (System,
  English, বাংলা, Español, Deutsch) covering settings, menus and
  ribbon tooltips, with locale-aware date and number formats and
  English fallback for untranslated strings.
- Settings → About: check-for-updates button wired to the
  auto-updater, live update status, and this changelog in-app.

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
