# MindVault help

Everything in `docs/` is user documentation. Start with the user guide;
the rest are deep dives on one feature each. In the app, `F1` (or the
ribbon **Help** button) shows your actual keyboard shortcuts and links
back here.

**No account, no subscription, open formats:** your vault is a folder of
plain markdown (`.md`), JSON Canvas (`.canvas`), and `.base` files.
MindVault works offline and never locks your notes in — see
[Data safety](#data-safety) below and the user guide's
[Data safety](user-guide.md#data-safety) section.

## Start here

- [User guide](user-guide.md) — install, first vault, writing,
  organising, built-in power tools, import/export, CLI.
- [Keyboard shortcuts](keyboard-shortcuts.md) — every default binding,
  editor keys, quick-switcher keys, and how to rebind.
- [Migrating from Obsidian](migration-from-obsidian.md) — open your vault
  in place, import settings/hotkeys, what happens to your plugins.

## Features

- [Search](search.md) — ranked search and Obsidian query operators.
- [Bookmarks](bookmarks.md) — notes, headings, blocks, searches, groups.
- [Tabs](tabs.md) — pinning, stacking, groups, overflow.
- [Link intelligence](link-intelligence.md) — backlinks, previews,
  outline, unlinked mentions.
- [Callouts & HTML](callouts-html.md) — callout spellings and the safe
  HTML subset.
- [Blocks, drag & multi-cursor](blocks-drag-multicursor.md) — block
  reorder handles and multi-cursor editing.
- [Templates](templates.md) — core templates and Templater-compatible
  scripting.
- [Vim mode](vim.md) — the supported vim subset and its gaps.
- [PDF](pdf.md) — viewer, search, thumbnails, page embeds, export.
- [Local AI](local-ai.md) — on-device related notes and tag suggestions;
  no cloud, no account.
- [Publish & URI scheme](publish-uri.md) — static-site export and
  `mindvault://` automation links.

## Customising

- [Themes](themes.md) — built-in, custom theme files, CSS-snippet
  equivalents.
- [Fonts](fonts.md) — editor/reading/monospace font settings.
- [Plugins](plugins.md) — the capability-gated plugin runtime and the
  Obsidian compatibility shim.

## Automation

- [MCP server](mcp.md) — expose the vault to AI tools over the Model
  Context Protocol (off by default). The `mindvault` CLI is covered in
  the [user guide](user-guide.md#automation-cli-and-mcp) and
  `mindvault --help`.

## Data safety

Notes are plain files; saves are atomic, deletes go to trash, external
edits are detected, and recovery snapshots guard against crashes.
MindVault needs no account and sends no telemetry (crash logs are local
and opt-in). If you delete the app, your vault folder is untouched and
readable by any markdown tool — including Obsidian.

## Performance

- [Benchmarks](benchmarks.md) — the numbers behind the speed claims, and
  the harness that keeps them honest in CI.
- [Obsidian comparison protocol](obsidian-comparison.md) — the fairness
  rules a MindVault-vs-Obsidian number must satisfy before it is
  published (same vault, same machine, release vs release).

## Still stuck?

- [GitHub issues](https://github.com/JaberChowdhury/MindVault/issues) —
  bug reports and feature requests. Settings → About → "copy
  diagnostics" gathers version and log details you can paste in (nothing
  is uploaded automatically).
- The [roadmap](../context/obsidian-parity-roadmap.md) tracks what is
  done, in progress, and honestly not there yet.
