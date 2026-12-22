# MindVault — All Remaining Waves Plan (Wave 5 → completion)

> Organised 2026-12-21 at MD's request. Source of truth for scope:
> `context/obsidian-parity-roadmap.md` (228 items: **86 done / 142 open** at
> planning time), `notes/mindvault-extensions-gpui.md`,
> `notes/mindvault-bezel-inventory.md`.
> **Every one of the 142 open roadmap items is assigned to exactly one wave**
> in the coverage table at the end — no orphans, no duplicates. Duplicate
> roadmap entries (e.g. Kanban, CLI, Tasks appear in two sections) are
> assigned to the same wave and closed together.
> Some open items may already be partly/fully landed by Waves 4–5 without
> being ticked (e.g. Tasks, find & replace, hover preview, inline tags):
> the owning wave's first job for those is verify → tick or finish.

## Standing rules for every wave

- **Branch/worktree:** wave branch `muse/wave-N` checked out in the persistent
  `/home/jaber/Documents/code/MindVault-muse` (MD watches files change there);
  workers in `MindVault-wt-<slug>` on `muse/wave-N-<slug>`; wave merges into
  `muse/dev` only when complete + tested, then push both; MD's main folder
  stays on `muse/dev`. Max **7 workers** per wave.
- **Build protocol (laptop i5-1240P, 15 GiB, no swap):** shared
  `CARGO_TARGET_DIR`, all cargo `flock`-serialised, `-j 6`, `nice -n 10`,
  lld; workers code + locked `cargo check` only; coordinator runs full
  tests + clippy once per wave. Never parallel cargo (load-58 incident).
- **Bezel-first:** check Bezel docs/repo + vendored crates before building
  anything; reuse components (palette, calendar, split/docking, table, list,
  keys, color picker, stats, automation, canvas, terminal, icon_picker).
- **Settings write-through** immediately; **Obsidian-identical default
  bindings**; no placeholder/fake UI — honest notices until real.
- **Visual verification:** every UI feature screenshot-verified one by one
  (seeded vault, `waveN-shots/`), before/after where it changes existing UI.
- **Exit gate (every wave):** all worker items merged or explicitly dropped
  with reason; full test suite green; clippy clean; roadmap ticked + synced
  (main folder + VM copy); screenshots delivered; `muse/dev` pushed;
  next wave branch created in `MindVault-muse`; gaps carried forward in
  writing. Commit/push early and often (load-shedding resilience).
- **Sequencing logic:** dependencies first (index → queries → views;
  registry → plugins; canvas → drawings), user value next, risky/platform
  work (sync, mobile, web) after the desktop app is complete, the dedicated
  **UI/UX wave (11) after all major surfaces exist** so it fixes the real
  final UI, then ecosystem/scale, quality/differentiators, and a final
  release wave with a second, smaller UI polish pass.

## Waves at a glance

| Wave | Theme | Roadmap items |
|---|---|---|
| 5 | Data views + automation (IN PROGRESS) | 17 |
| 6 | Built-in extensions + plugin runtime + CI | 14 |
| 7 | Editor core depth + architecture hardening | 15 |
| 8 | Writing experience | 16 |
| 9 | Navigation, search, organisation | 18 |
| 10 | Viewers, media, import/export, visual | 14 |
| 11 | **UI/UX only — big to minor fixing** | 16 |
| 12 | Ecosystem, sync, publish, mobile, web | 13 |
| 13 | Quality + differentiators (AI, git-native) | 9 |
| 14 | Release, docs, final polish | 10 |
| | **Total open items covered** | **142** |

---

## Wave 5 — Data views + automation (IN PROGRESS)

**Theme:** structured data over the vault (Bases/Dataview/Kanban) + machine
interfaces (MCP/CLI) + graph polish. **Depends on:** vault index, properties,
Tasks fence (W4), Bezel sync (W4). **Entry:** `muse/wave-5` in
`MindVault-muse`. **Visual:** graph, Bases table, Kanban board, Dataview
fence, icon picker, terminal, MCP/CLI transcripts.

Workers (7):
1. **MCP server** — "MCP server for the app", capability-gated, off by
   default; "MCP/CLI visual testing via ui::automation accessibility tree".
2. **App CLI** — "App CLI" + "CLI" (duplicate entry, close together).
3. **Iconic graph** — "Iconic note graph + relations polish".
4. **Dataview** — "Dataview DQL" + "Dataview-style queries" +
   "Dataview/Tasks/Kanban fences via markdown set_block_renderer".
5. **Bases** — "Bases (database views)" (table first) +
   "Bases/table view on ui::table; filters via ui::multi_select/combobox".
6. **Kanban** — "Kanban boards" ×2 (both roadmap entries, one implementation).
7. **Icons + terminal** — "Icons" + "Iconize built-in via upstream
   ui::icon_picker" + "Integrated terminal via upstream bezel-terminal".
   Plus verify/tick "Tasks" + "Task management" (landed W4, unticked).

**Exit:** queries/views work on a seeded vault; MCP off-by-default proven;
CLI documented; screenshots per feature.

## Wave 6 — Built-in extensions + plugin runtime + CI

**Theme:** the remaining top Obsidian plugins as built-ins, the extension
runtime they hint at, and CI so everything after is guarded.
**Depends on:** Canvas (W4) for drawings, registry (W3), index (W1).
**Visual:** drawing editor, git panel, search results, linter settings,
plugin example, CI badges.

Workers (7):
1. **Excalidraw** — "Drawing (Excalidraw-compat)" + "Drawings";
   `.excalidraw.md` render/edit, SVG/PNG export, embeds; reuse bezel-canvas
   + excalidraw-render crate where sensible.
2. **Templater-compat** — "Dynamic templates", clean-room `<% tp.* %>`
   subset (Templater is AGPL — no code reuse), prompts, cursor placement.
3. **Omnisearch + operators** — "Ranked search" (tantivy/BM25, PDF text)
   + "Search operators" (`path: file: tag: line: section: task:` regex,
   negation, OR, `[key:value]`).
4. **Git panel** — "Git panel" stage/commit/pull/push, auto-commit opt-in,
   branch switcher (feeds W12 sync + W13 git-native).
5. **Linter** — "Linter" format-on-save rules (YAML/headings/spacing),
   per-rule settings write-through.
6. **Plugin runtime** — "Plugin API design doc" → "Plugin host v1" +
   "Extension system" + "Plugin safety story": QuickJS (rquickjs/gpui-shell
   pattern) or WASM, capability grants, example plugin, never eval
   note-embedded JS by default. Include "GPUI Kit migration spike" decision
   input here (stay Bezel vs migrate) before committing the host API.
7. **Packaging/CI foundation** — "CI" (build/test/clippy/fmt Linux/macOS/
   Windows) + "Dependency audit" (`cargo audit`, Bezel sync process).

**Exit:** CI green on all three OSes; example plugin loads sandboxed;
drawing round-trips an Obsidian-made `.excalidraw.md`.

## Wave 6.5 — Dedicated stress wave (MD addition 2026-12-21)

**Theme:** measure and harden under load before deeper editor changes.
Wave 6 scenario audit (`context/scenario-audit.md`, tab-overflow +
diff/history + all-surface stress) feeds its defect list. Harness then
re-run as a gate in W11 (UI), W13 (perf budgets), W14 (release).
Full plan: `~/workspace/notes/mindvault-stress-wave.md` (VM notes).

**Levels (seeded vault generator, deterministic):**
- **L0 Baseline**: 100 notes, 5 tabs; cold start, idle RSS/CPU.
- **L1 Power user**: 2k notes, 20 tabs, graph/search/tags, 200 attachments.
- **L2 Heavy**: 10k notes, 60 tabs, splits 2x2, 1MB note, 100x20 table,
  500 wikilinks, canvas 500 cards, kanban 1k, bases 5k rows, dataview 10k.
- **L3 Extreme**: 50k notes, 100 tabs, 5MB/50k-line note, 10k-line diff,
  5k-commit history, deep explorer, graph cap, terminal flood, MCP/CLI bulk.
- **L4 Hostile**: corrupted state/frontmatter, read-only vault, symlink
  loops, huge binaries, unicode/RTL/emoji, watcher storm 1k changes/min,
  disk-full save, kill -9 during save (recovery), clock skew.
- **L5 Soak/leak**: 2h+ scripted open/close/edit/search/graph/canvas/
  terminal loop; RSS slope, retained source, fds, undo/snapshot growth;
  plateau vs start (extends Wave 4 harness).

**Metrics:** cold/warm start, index time, search p50/p95,
keystroke-to-paint, scroll fps, tab switch, graph layout, diff render,
PDF export, idle CPU, peak/steady RSS, memory/1k notes, disk writes,
crash/hang count, data-loss hash check. VM + laptop CPU, release build.

**Budgets (initial):** idle CPU ~0; L1 RSS <400MiB; search p95 <100ms
at L2; keystroke <16ms; no RSS growth trend L5; zero data loss L4;
graceful caps (graph/diff/table) with honest UI, never hang/OOM.

Workers (7): harness+generator (script/stress, CI smoke L0/L1);
memory/leak; editor/render perf; index/search/graph scale;
diff/history/git scale; data-safety hostile; fix crew (top defects,
re-run, before/after numbers).

**Exit:** `context/stress-report.md` per-level table, budgets pass/fail,
L2/L3 screenshots (tabs overflow, graph cap, diff), defects fixed vs
deferred with owner wave; harness committed, L0/L1 in CI.

## Wave 7 — Editor core depth + architecture hardening

**Theme:** markdown correctness (nothing silently dropped) + the two
refactors everything else stands on. **Depends on:** markdown/editor crates.
**Visual:** math, footnotes, callouts, folding, vim mode indicator,
spellcheck underlines.

Workers (7):
1. **Math** — "Math rendering" `$inline$`/`$$block$$`, KaTeX-compatible
   subset, native renderer decision documented.
2. **Footnotes + reference links** — "Footnotes" + "Reference-style links
   preserved" (parser currently drops both = data-loss class).
3. **HTML/comments/marks** — "Raw HTML handling" + "Obsidian comments" +
   "Highlight `==text==`" + "Callouts: Obsidian syntax" (foldable, custom).
4. **Folding** — "Heading folding" + "List folding + indent guides";
   verify/tick "Find & replace in note" (landed W4).
5. **Vim mode** — "Vim mode" modal editing, Obsidian-compatible subset.
6. **Spellcheck** — "Spellcheck" underline/suggestions/dictionaries/ignore.
7. **Architecture** — "Stable note identity" (kill Vec-index references) +
   "Split app.rs" + "Fuzz markdown round-trip" harness wired into CI.

**Exit:** round-trip fuzz clean on seeded corpus; no parser drops;
stable IDs everywhere tabs/history/bookmarks reference notes.

## Wave 8 — Writing experience

**Theme:** the daily typing feel. **Depends on:** W7 editor work, settings
write-through (W4). **Visual:** focus mode, font settings, line numbers,
emoji picker, slash menu, selection stats.

Workers (7):
1. **Focus** — "Typewriter / focus mode" + "Readable line length setting
   wired" + "Line numbers in source mode".
2. **Fonts/zoom** — "Font settings" (editor/reading/mono, size, Ctrl +/-/0).
3. **Indent/pairing** — "Tab/indent settings" + "Auto-pair markdown" +
   "Smart lists" + "Strict line breaks setting".
4. **Paste** — "Paste URL over selection → link" + rich-text conversion.
5. **Block manipulation** — "Drag-and-drop blocks" + "Multi-cursor /
   column selection".
6. **Small commands** — "Word count goals / selection stats" +
   "Emoji picker" + "Insert date/time commands" + "Slash commands in
   editor" (full coverage audit).
7. **RTL/IME** — "RTL / complex script support" bidi + IME audit + fixes.

**Exit:** typing-feel checklist vs Obsidian side by side; all settings
persist across restart (proven per setting).

## Wave 9 — Navigation, search, organisation

**Theme:** finding and organising at vault scale. **Depends on:** index,
W6 search operators, W7 stable IDs. **Visual:** stacked/pinned tabs,
switcher, bookmarks, explorer drag, reports, properties view.

Workers (7):
1. **Tabs** — "Stacked tabs" + "Pinned tabs" + "Tab groups / colour".
2. **Switcher** — "Quick switcher upgrades" (headings, aliases, recents,
   create-on-Enter).
3. **Vault replace** — "Search & replace across vault" preview + confirm.
4. **Bookmarks++** — headings/blocks/searches/folders/groups; "Bookmark N
   tabs" works.
5. **Explorer** — "File explorer upgrades" (drag-move, multi-select,
   folder notes, excluded files, auto-reveal).
6. **Link intelligence** — "Page preview / hover popover" +
   "Wikilink hover preview via ui::hover_card…" + "Backlinks in document"
   + "Outline upgrades"; verify/tick "Inline tag parsing + autocomplete"
   (landed W3).
7. **Organisation reports** — "Properties view" + "Tag rename/merge" +
   "Orphan / dead-end reports" + "Vault statistics" + "Note composer" +
   "Random note".

**Exit:** 10k-note seeded vault stays responsive in explorer/search/graph;
broken-link report matches ground truth.

## Wave 10 — Viewers, media, import/export, visual

**Theme:** everything that isn't a markdown note. **Depends on:**
attachments (W2), canvas (W4). **Visual:** PDF/image/media viewers, slides,
mind map, chart block, import wizard, export dialog.

Workers (7):
1. **Reading view** — "True reading view" per-tab mode memory.
2. **PDF viewer** — in-app PDF, page nav, text selection,
   `![[file.pdf#page=3]]`; + "PDF export quality" (batch/booklet/templates).
3. **Image + media** — "Image viewer" (zoom/pan/EXIF) +
   "Audio/video playback" + audio recorder parity.
4. **Web + link cards** — "Web viewer" (Linux WebView decision from W12
   item pulled forward as spike; fallback: reader-mode fetch) +
   "Link preview cards" offline-first cache.
5. **Slides + mind map + charts** — "Slides", "Mind map view",
   "Chart blocks" (```chart YAML).
6. **Print/export** — "Print" (HTML single + vault site) +
   "Export formats" (DOCX/ODT via pandoc, copy as HTML).
7. **Importers** — Notion zip + generic markdown first, then
   Evernote/Bear/Roam/Keep/Zotero; "Mermaid first-class" live editor +
   SVG/PNG export + gallery.

**Exit:** a vault full of PDFs/images/media/slides opens without leaving
the app; Notion export imports losslessly on fixture.

## Wave 11 — UI/UX ONLY (big to minor fixing)

**Theme:** NO new features. One entire wave making the whole app feel
designed: layout, spacing, typography, icons, menus, tooltips, empty
states, loading states, focus rings, hover states, drag feedback,
responsive panes, theme consistency across all bundled themes, animation/
motion, and minor papercuts. **Placed here deliberately:** every major
surface (W5–W10) now exists, so fixes apply to the real final UI instead
of being redone; before ecosystem/release so screenshots/docs show the
polished app. **Method:** full-app screenshot audit first (every panel,
dialog, menu, empty/loading/error state, light+dark+glass, narrow/wide
window), papercut list ranked big→minor, **before/after screenshot per
fix**, no behaviour changes without a test. Roadmap items owned here are
the UI-shaped ones; the rest of the wave is the audit list itself.
**Reference:** Obsidian catalogue `~/workspace/notes/obsidian-reference/
INDEX.md` (20 shots) side-by-side per surface; glassmorphic theme audit
(translucency/blur/contrast/borders/perf). Reference gaps added to
roadmap 2026-12-21 (keychain W6/W12, slow-startup/HW-accel W6.5/W13,
custom icon/native menus/window frame/settings window, inline title +
properties-in-document, confirm-delete/delete-attachments/focus-new-tabs/
default-file, backlinks footer, canvas behaviour settings, pinned palette
commands, copy-path variants, hotkey conflicts/filter chips — mostly
W11 settings/menu completeness, assignments in roadmap section).

Workers (7):
1. **Layout & responsive panes** — "Split panes + dockable sidebars on
   ui::split + ui::docking + ui::drag" finished properly (drag tabs
   between panes, nested splits), "Virtualize explorer/search/tags with
   ui::list; tree via ui::tree", pane min-widths, inspector squeeze class
   of bugs everywhere.
2. **Settings UI completeness** — "Files & links settings", "Editor
   settings", "Appearance settings", "Core plugins toggles",
   "Settings search", "Per-vault settings UI": every row real, grouped,
   searchable, write-through, consistent controls.
3. **Explorer & navigation UX** — "Navigator explorer mode",
   "Calendar pane on ui::date::Calendar; date properties use same picker",
   ribbon/sidebar/status-bar consistency, tooltips on everything.
4. **Command surfaces** — "Commander" (ribbon/titlebar/statusbar pins,
   macros), "Formatting toolbar", menus/context-menus audit (order,
   icons, shortcuts shown, disabled states honest).
5. **Theme & visual consistency** — "Glass/native window chrome",
   contrast/legibility pass over all theme families, typography scale,
   spacing rhythm, icon sizing/alignment, empty/loading/error states.
6. **Keyboard & focus** — "Obsidian-identical default keyboard bindings"
   final audit + "Keyboard-first power UX" (which-key chord hints),
   focus visibility, keyboard-only flows end to end.
7. **Accessibility + motion** — "Accessibility audit" (screen-reader tree
   via ui::automation, focus order, contrast), animation/motion polish
   (crates/motion), hover/drag feedback, reduced-motion respect.

**Exit:** before/after gallery for every fix; papercut list empty or
explicitly deferred to W14 polish; a11y tree walk passes; all themes
screenshot-checked. **No feature merges this wave** — anything functional
found goes to W12+ backlog.

## Wave 12 — Ecosystem, sync, publish, mobile, web

**Theme:** beyond one desktop. **Depends on:** plugin host (W6), git panel
(W6), CLI/URI foundations (W5), polished UI (W11) for store/docs shots.
**Visual:** plugin browser, theme browser, sync conflict UI, publish
preview, mobile companion, web build.

Workers (7):
1. **Plugin registry** — "Plugin registry / browser" install/update/
   enable/safe-mode.
2. **Obsidian compat** — "Obsidian plugin compatibility layer" feasibility
   spike → subset if viable; "Custom hotkey profiles / import Obsidian
   config" migration either way.
3. **User themes** — "Theme system for users" (files + browser) +
   "CSS snippets equivalent" live reload.
4. **Sync** — "Sync strategy" git-based auto-commit/pull/push + conflict
   UI first; "Remote sync targets" S3/WebDAV; E2E service design only.
5. **Publish** — "Publish" static site (graph/search/backlinks) deployable
   anywhere; "URI scheme" `mindvault://` automation.
6. **Mobile** — "Mobile apps" read/capture companion first (GPUI mobile
   story verified), full editor if feasible.
7. **Web + platforms** — "Web version" WASM editor/markdown;
   "Web viewer: bezel-browser is macOS/Windows/web only…" decision
   implemented; "macOS/Windows QA" chrome/menus/dialogs.

**Exit:** a second device can capture + sync a note end to end; published
site from seeded vault; plugin/theme install from browser works.

## Wave 13 — Quality + differentiators

**Theme:** prove "better than Obsidian" and harden. **Depends on:** CI
(W6), perf instrumentation (W4), index. **Visual:** AI panel, related
notes, git time-machine, benchmark page, diagnostics.

Workers (7):
1. **Local AI** — "Local-first AI (optional, offline)" embeddings on-device.
2. **Semantic search** — "Semantic search + auto-tagging suggestions";
   "AI panel (BYO key)" as the optional cloud counterpart.
3. **Git-native depth** — "Git-native vault": blame, stash, branch
   switcher, time-machine scrub, auto-commit snapshots.
4. **Multi-window** — "Multi-window done right" shared vault model/index.
5. **Error handling** — "Error handling pass" (tracing, log location,
   no silent `let _ =` on IO) + "Tests for app/" coverage push.
6. **Performance budgets** — "Performance budgets" 10k-note timings in CI,
   incremental index, virtualisation proof.
7. **Data-safety as feature** — "Data-safety guarantees as a feature"
   (guarantees doc + tests proving each: atomicity, snapshots, trash,
   conflicts, round-trip).

**Exit:** budgets enforced in CI; semantic search works fully offline;
guarantees each backed by an automated test.

## Wave 14 — Release, docs, final polish

**Theme:** ship it. Includes the **second, smaller UI polish pass**
(re-audit after W12–13 surfaces, papercuts only, before/after shots).
**Depends on:** everything. **Visual:** release screenshots, docs site,
update dialog, final gallery.

Workers (7):
1. **Release builds** — Linux AppImage/deb/rpm/Flatpak, macOS dmg
   signed+notarized, Windows installer, auto-update.
2. **About/updates + crash** — "About / updates" real version/changelog;
   "Crash reporting (opt-in, local-first)" local log + diagnostics copy.
3. **i18n** — "Internationalisation" string extraction + first locales,
   date/number formats.
4. **Docs** — "Docs site + help" (user docs, shortcut reference,
   migration-from-Obsidian guide; Help ribbon points here).
5. **README + positioning** — "README refresh"; "No account, no
   subscription, open formats" stated loudly; "Battery/memory footprint"
   measured + published.
6. **Benchmarks** — "Instant everything" vs Obsidian published, kept in
   CI; "Visual regression tests" golden PNGs per theme/mode in CI.
7. **Final UI polish pass** — W11-style audit, small fixes only,
   before/after screenshots; release-candidate freeze checklist.

**Exit:** tagged release installable on Linux/macOS/Windows; docs live;
roadmap 228/228 or every remainder explicitly re-scoped by MD.

---

## Coverage checklist — every open roadmap item → exactly one wave

Generated from the roadmap's 142 open items at planning time; titles
quoted verbatim (truncated at " — " for readability). If the roadmap
gains items later, assign them here before starting that wave.


### Wave 5 (17 items)

- [ ] W5: Bases (database views) _(roadmap L113)_
- [ ] W5: Dataview-style queries _(roadmap L114)_
- [ ] W5: Task management _(roadmap L160)_
- [ ] W5: Kanban boards _(roadmap L201)_
- [ ] W5: Tasks _(roadmap L307)_
- [ ] W5: Dataview DQL _(roadmap L309)_
- [ ] W5: Kanban boards _(roadmap L310)_
- [ ] W5: Icons _(roadmap L317)_
- [ ] W5: MCP server for the app _(roadmap L340)_
- [ ] W5: App CLI _(roadmap L341)_
- [ ] W5: Iconic note graph + relations polish _(roadmap L342)_
- [ ] W5: CLI _(roadmap L238)_
- [ ] W5: Bases/table view on ui::table; filters via ui::multi_select/combobox _(roadmap L365)_
- [ ] W5: Dataview/Tasks/Kanban fences via markdown set_block_renderer _(roadmap L371)_
- [ ] W5: Iconize built-in via upstream ui::icon_picker + Icon::named _(roadmap L375)_
- [ ] W5: Integrated terminal via upstream bezel-terminal (host PTY) _(roadmap L376)_
- [ ] W5: MCP/CLI visual testing via ui::automation accessibility tree _(roadmap L379)_

### Wave 6 (14 items)

- [ ] W6: Drawings _(roadmap L145)_
- [ ] W6: CI _(roadmap L243)_
- [ ] W6: Dependency audit _(roadmap L261)_
- [ ] W6: Git panel _(roadmap L311)_
- [ ] W6: Ranked search _(roadmap L312)_
- [ ] W6: Dynamic templates _(roadmap L308)_
- [ ] W6: Linter _(roadmap L318)_
- [ ] W6: Drawing (Excalidraw-compat) _(roadmap L321)_
- [ ] W6: Plugin API design doc _(roadmap L224)_
- [ ] W6: Plugin host v1 _(roadmap L225)_
- [ ] W6: Extension system _(roadmap L327)_
- [ ] W6: Plugin safety story _(roadmap L280)_
- [ ] W6: Search operators _(roadmap L136)_
- [ ] W6: GPUI Kit migration spike _(roadmap L326)_

### Wave 7 (15 items)

- [x] W7: Math rendering _(roadmap L149)_
- [ ] W7: Footnotes _(roadmap L150)_
- [ ] W7: Reference-style links preserved _(roadmap L151)_
- [ ] W7: Raw HTML handling _(roadmap L152)_
- [ ] W7: Obsidian comments _(roadmap L153)_
- [ ] W7: Highlight `==text==` _(roadmap L154)_
- [ ] W7: Callouts: Obsidian syntax _(roadmap L155)_
- [ ] W7: Find & replace in note _(roadmap L156)_
- [ ] W7: Heading folding _(roadmap L157)_
- [ ] W7: List folding + indent guides _(roadmap L158)_
- [ ] W7: Vim mode _(roadmap L168)_
- [ ] W7: Spellcheck _(roadmap L169)_
- [x] W7: Fuzz markdown round-trip _(roadmap L260)_
- [x] W7: Stable note identity _(roadmap L257)_
- [x] W7: Split app.rs _(roadmap L256)_

### Wave 8 (16 items)

- [ ] W8: Typewriter / focus mode _(roadmap L170)_
- [ ] W8: Readable line length setting wired _(roadmap L171)_
- [ ] W8: Line numbers in source mode _(roadmap L172)_
- [ ] W8: Strict line breaks setting _(roadmap L173)_
- [ ] W8: Font settings _(roadmap L174)_
- [ ] W8: Tab/indent settings _(roadmap L175)_
- [ ] W8: Auto-pair markdown _(roadmap L176)_
- [ ] W8: Smart lists _(roadmap L177)_
- [ ] W8: Paste URL over selection → link; paste markdown/HTML rich text conversion. _(M)_ _(roadmap L178)_
- [ ] W8: Drag-and-drop blocks _(roadmap L179)_
- [ ] W8: Multi-cursor / column selection _(roadmap L180)_
- [ ] W8: Word count goals / selection stats _(roadmap L181)_
- [ ] W8: RTL / complex script support _(roadmap L182)_
- [ ] W8: Emoji picker _(roadmap L183)_
- [ ] W8: Insert date/time commands with format setting. _(S)_ _(roadmap L184)_
- [ ] W8: Slash commands in editor _(roadmap L123)_

### Wave 9 (18 items)

- [x] W9: Page preview / hover popover _(roadmap L100)_
- [x] W9: Properties view _(roadmap L110)_
- [x] W9: Inline tag parsing + autocomplete _(roadmap L112)_
- [x] W9: Note composer _(roadmap L121)_
- [x] W9: Random note _(roadmap L122)_
- [x] W9: Stacked tabs _(roadmap L130)_
- [x] W9: Pinned tabs _(roadmap L132)_
- [x] W9: Tab groups / colour _(roadmap L133)_
- [x] W9: Quick switcher upgrades _(roadmap L135)_
- [x] W9: Search & replace across vault _(roadmap L137)_
- [x] W9: Bookmarks++ _(roadmap L138)_
- [x] W9: File explorer upgrades _(roadmap L139)_
- [x] W9: Outline upgrades _(roadmap L202)_
- [x] W9: Backlinks in document _(roadmap L203)_
- [x] W9: Tag rename/merge across vault. _(M)_ _(roadmap L204)_
- [x] W9: Orphan / dead-end reports _(roadmap L205)_
- [x] W9: Vault statistics _(roadmap L206)_
- [x] W9: Wikilink hover preview via ui::hover_card; autocomplete via editor _(roadmap L369)_

### Wave 10 (14 items)

- [ ] W10: Slides _(roadmap L144)_
- [ ] W10: True reading view _(roadmap L188)_
- [ ] W10: PDF viewer _(roadmap L189)_
- [ ] W10: Image viewer _(roadmap L190)_
- [ ] W10: Audio/video playback _(roadmap L191)_
- [ ] W10: Web viewer _(roadmap L192)_
- [ ] W10: Link preview cards _(roadmap L193)_
- [ ] W10: Print _(roadmap L194)_
- [ ] W10: Export formats _(roadmap L195)_
- [ ] W10: Importers _(roadmap L196)_
- [ ] W10: Mind map view _(roadmap L319)_
- [ ] W10: Chart blocks _(roadmap L320)_
- [ ] W10: PDF export quality _(roadmap L272)_
- [ ] W10: Mermaid first-class _(roadmap L271)_

### Wave 11 (16 items)

- [ ] W11: Files & links settings _(roadmap L210)_
- [ ] W11: Editor settings _(roadmap L211)_
- [ ] W11: Appearance settings _(roadmap L212)_
- [ ] W11: Core plugins toggles _(roadmap L213)_
- [ ] W11: Settings search _(roadmap L215)_
- [ ] W11: Per-vault settings UI _(roadmap L216)_
- [ ] W11: Commander _(roadmap L315)_
- [ ] W11: Formatting toolbar _(roadmap L316)_
- [ ] W11: Navigator explorer mode _(roadmap L323)_
- [ ] W11: Calendar pane on ui::date::Calendar; date properties use same picker _(roadmap L363)_
- [ ] W11: Split panes + dockable sidebars on ui::split + ui::docking + ui::drag _(roadmap L364)_
- [ ] W11: Virtualize explorer/search/tags with ui::list; tree via ui::tree _(roadmap L366)_
- [ ] W11: Glass/native window chrome _(roadmap L273)_
- [ ] W11: Keyboard-first power UX _(roadmap L278)_
- [ ] W11: Obsidian-identical default keyboard bindings _(roadmap L346)_
- [x] W11: Accessibility audit _(roadmap L247)_ — muse/wave-11-a11y

### Wave 12 (13 items)

- [ ] W12: Plugin registry / browser _(roadmap L226)_
- [x] W12: Obsidian plugin compatibility layer (subset shim; feasibility in context/obsidian-compat.md) — muse/wave-12-obsidian
- [ ] W12: Theme system for users _(roadmap L228)_
- [ ] W12: CSS snippets equivalent _(roadmap L229)_
- [x] W12: Custom hotkey profiles / import Obsidian config — muse/wave-12-obsidian
- [ ] W12: Sync strategy _(roadmap L234)_
- [ ] W12: Publish _(roadmap L235)_
- [ ] W12: Mobile apps _(roadmap L236)_
- [ ] W12: Web version _(roadmap L237)_
- [ ] W12: URI scheme _(roadmap L239)_
- [ ] W12: Remote sync targets _(roadmap L329)_
- [ ] W12: Web viewer: bezel-browser is macOS/Windows/web only, Linux disabled — _(roadmap L380)_
- [ ] W12: macOS/Windows QA _(roadmap L245)_

### Wave 13 (9 items)

- [ ] W13: Tests for app/ _(roadmap L254)_
- [ ] W13: Error handling pass _(roadmap L258)_
- [ ] W13: Performance budgets _(roadmap L259)_
- [x] W13: Git-native vault _(roadmap L270)_ — muse/wave-13-gitnative
- [ ] W13: Local-first AI (optional, offline) _(roadmap L274)_
- [x] W13: Semantic search + auto-tagging suggestions on top of local embeddings. _(M, after above)_ _(roadmap L275)_
- [ ] W13: Data-safety guarantees as a feature _(roadmap L276)_
- [ ] W13: Multi-window done right _(roadmap L279)_
- [x] W13: AI panel (BYO key) _(roadmap L328)_

### Wave 14 (10 items)

- [ ] W14: About / updates _(roadmap L214)_
- [ ] W14: Release builds _(roadmap L244)_
- [ ] W14: Crash reporting (opt-in, local-first) _(roadmap L246)_
- [ ] W14: Internationalisation _(roadmap L248)_
- [ ] W14: Docs site + help _(roadmap L249)_
- [ ] W14: README refresh _(roadmap L250)_
- [ ] W14: Visual regression tests _(roadmap L255)_
- [ ] W14: Instant everything _(roadmap L269)_
- [ ] W14: No account, no subscription, open formats _(roadmap L277)_
- [ ] W14: Battery/memory footprint _(roadmap L281)_

