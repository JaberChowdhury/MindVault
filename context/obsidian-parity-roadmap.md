# MindVault — Obsidian Parity & "Better Than Obsidian" Roadmap

> Purpose: everything MindVault needs to become a daily-driver Obsidian replacement,
> and then to be _better_ than Obsidian — native, fast, git-native, no Electron.
> Audited against the actual code on **2026-12-21**, baseline commit **`ddc6d69`**
> ("UI improvements: frontmatter stripping, light theme preview, hotkeys settings,
> outline/backlinks polish"). Items marked _(verify)_ could not be fully confirmed
> from code reading alone — check behaviour before starting work on them.

## How to read this

- **P0** — blocks daily-driver use: data loss, broken core workflows, fake UI.
  Do these before any new feature.
- **P1** — major Obsidian features that are missing. This is the parity core.
- **P2** — editor polish and secondary Obsidian features.
- **P3** — ecosystem, extensibility, sync/publish/mobile, distribution.
- **★ Differentiators** — where MindVault can beat Obsidian, not just match it.
- Effort: **S** = hours–a day, **M** = days–a week, **L** = weeks / new subsystem.
- Locations name where the work most likely lives (`app/src/app.rs` unless noted).

---

## ✅ Already done (baseline at ddc6d69)

- [x] Open a real folder as a vault; recursive `.md` scan with skip-list, caps at 20k notes / 10k folders
- [x] Lazy-loaded notes (content read on first open), tabs with per-tab editor + undo, dirty tracking
- [x] File explorer tree with context menus, keyboard navigation, sort, reveal-in-tree
- [x] File ops: new note/folder, rename, delete, duplicate, move-to-folder, merge-file-with
- [x] Bookmarks panel; outline panel; backlinks panel (title string match — see P0)
- [x] Quick switcher (Ctrl/Cmd+O), back/forward history, open in new window
- [x] Block editor (live preview) + source mode toggle; slash menu; GFM alerts/callouts (5 kinds)
- [x] Tables, task lists, code fences with tree-sitter highlighting (~20 languages), images, bookmark cards
- [x] Full Mermaid renderer + viewer with zoom/pan (crates/mermaid)
- [x] Settings modal (Appearance themes incl. glass + opacity, git toggle, hotkeys list)
- [x] 29 bundled theme families, light/dark + glass appearances
- [x] Git integration: status badges in explorer, per-file version history with split/unified diff viewer
- [x] PDF export with page/theme/font/margin options, persisted prefs
- [x] Persisted UI state (vault, tabs, bookmarks, theme, panel widths) in `~/.config/mindvault/state.json`
- [x] Word/character count in status bar; readable line length toggle
- [x] Headless screenshot example (`app/examples/shot.rs`) — great for visual regression tests
- [x] Strict lints (app denies unwrap/expect/panic/todo), `./script/clippy` gate
- [x] ~1,000 tests in framework crates (ui/markdown/editor/mermaid/syntax)

---

## 🔴 P0 — Data safety & core correctness (do first)

### Data loss risks found in audit

- [x] **Stop destroying frontmatter on save** — `strip_frontmatter` (app.rs:920) removes YAML on load and the stripped text becomes the note source, so the next save deletes the user's properties forever. Preserve frontmatter separately and write it back. _(M)_
- [x] **Autosave** — saving is manual Ctrl+S only; closing a tab or quitting loses edits. Debounced autosave on edit + save-all on quit/window close. _(M)_
- [x] **Unsaved-changes guard** — closing a dirty tab/app silently drops the dirty flag. Prompt or autosave; never silent. _(S, if autosave lands this is mostly covered)_
- [x] **Surface save errors** — writes use `let _ = fs::write(...)` everywhere; a failed save looks like success. Toast/banner with retry. _(S)_
- [x] **Atomic saves** — write to temp file + rename so a crash mid-write can't truncate a note. _(S)_
- [x] **External change detection / file watching** — no watcher: edits from other apps, git pull, or sync tools are invisible and can be overwritten. Watch vault (notify crate), reload clean notes, conflict-prompt dirty ones. _(M)_
- [x] **Delete goes to trash, with confirmation** — `delete_note` calls `remove_file` immediately, no confirm, no undo. Use OS trash + confirm dialog. _(S)_
- [x] **File recovery / snapshots** — previous version snapshotted on save (throttled 1/min, deduped, 50/note, 30 days) under vault `.mindvault/snapshots/`, manual + pre-restore snapshots, restore dialog in explorer/editor menus (`app/src/recovery.rs`). Original: Obsidian keeps local snapshots; MindVault has none if a note is mangled. Periodic snapshot store under vault `.mindvault/` or config dir, with restore UI. _(M)_
- [x] **Crash recovery** — dirty buffers (incl. untitled) persisted throttled to `~/.config/mindvault/recovery.json`, restored marked-unsaved on relaunch/vault open, cleared on clean shutdown/discard; external-change conflicts preserved. Original: persist dirty buffers so a crash doesn't lose work; restore session incl. unsaved text on relaunch. _(M)_

### Broken / fake UI found in audit (fix or remove — fake buttons erode trust)

- [x] **Ribbon "Graph view"** currently opens note index 0 (`show(0)`). Wire to real graph (P1) or disable until then. _(S)_
- [x] **Ribbon "Canvas"** currently opens note index 2 (`show(2)`). Same. _(S)_
- [x] **Ribbon "Help"** currently opens note index 0. Point at docs/shortcuts or remove. _(S)_
- [x] **Ribbon "Tags"** opens Backlinks panel. Wire to real tags pane (P1) or remove. _(S)_
- [x] **Ribbon "Command palette"** just focuses search. Build the real palette (P1). _(S to disable, M to build)_
- [x] **Ribbon "Daily note"** only finds a note literally titled "Daily note". Implement real daily notes (P1). _(S)_
- [x] **Editor menu dead items**: "Split right", "Split down", "Add file property", "Replace...", "Open linked view", "New drawing" have no handler. Implement (P1/P2) or remove from menu. _(S)_
- [x] **Tabs menu dead items**: "Stack tabs" and "Bookmark N tabs" do nothing. Implement or remove. _(S)_
- [x] **Explorer "New drawing"** is an explicit no-op. Implement drawings (P2) or remove. _(S)_
- [x] **"Publish current file"** only saves + copies markdown to clipboard. Rename to what it does, or build real publish (P3). _(S)_
- [x] **Settings → Editor tab is decorative** — readable line length / strict line breaks / line numbers are "(planned)" info rows, and readable-line-length state shown there is hardcoded "On" regardless of the real toggle. Wire real settings. _(M)_
- [x] **Settings → General placeholders** — vault name hardcoded "Bezel vault", "Files & links: Default" placeholder. Show real vault name; implement the settings. _(S)_
- [x] **Settings → About** says "Bezel Notes", not MindVault. Fix branding everywhere (also window title, actions namespace is internal-only, fine). _(S)_
- [x] **Hotkeys settings are display-only** — no rebinding, and list is hardcoded (can drift from real bindings). Make bindings data-driven + rebindable (P1). _(M)_

### Core workflows that are silently incomplete

- [x] **Full-text search must cover unopened notes** — notes are lazy-loaded with empty `source`, and `matches()` only searches title + in-memory source, so search misses every note not yet opened this session. Build a vault index (see below). _(M)_
- [x] **Backlinks must cover unopened notes** — same root cause: `backlinks()` scans in-memory source only. Fix via index. _(M, shared with search)_
- [x] **Vault index** — background indexer over all notes: content, links, tags, headings, frontmatter; incremental on file change. This unlocks search, backlinks, graph, tags, properties, Bases. _(L — the single most important architectural piece)_
- [x] **Rename/move must update links** — renaming or moving a note breaks every `[[link]]` to it; Obsidian rewrites them. Requires index + link rewriting. _(M)_
- [x] **Wikilinks as real links** — no wikilink support in crates/markdown or crates/editor (no `[[...]]` parsing, no click-to-open, no autocomplete). Backlinks only string-match the syntax. Parse `[[note]]`, `[[note|alias]]`, `[[note#heading]]`, `[[note#^block]]`; click navigates; `[[` autocomplete. _(L)_
- [x] **Attachments in explorer** — vault scan only collects `.md`; images/PDFs/audio in the vault are invisible. Show all files (with type icons), open non-md in viewer/default app. _(M)_
- [x] **Image paste/drop actually stores files** — editor has an ImageStore hook but the app never installs one and never sets editor base dir, so pasted/dropped images have nowhere to go _(verify)_. Install store writing to vault attachments folder, insert relative link. _(M)_
- [x] **Relative image/link resolution** — resolve `![](../img.png)` and md links against note location/vault root. _(M, with above)_
- [x] **Multiple vaults** — one vault at a time, no vault switcher/list of recent vaults. Obsidian users keep several. _(M)_
- [x] **Per-vault config** — settings/state are global (`~/.config/mindvault/state.json`); Obsidian stores `.obsidian/` per vault so config travels with the vault. Move vault-scoped state into `<vault>/.mindvault/`. _(M)_

---

## 🟠 P1 — Major Obsidian features missing (parity core)

### Linking & knowledge graph

- [x] **Graph view** — global force-directed link graph (the ribbon button exists but is fake). Needs vault index. Filters: search query, tags, folders, orphans toggle, attachment toggle; node sizing by degree; hover highlight neighbours. _(L)_
- [x] **Local graph** — graph centred on current note with depth control. _(M, after global graph)_
- [x] **Outgoing links pane** — links from current note, incl. unresolved (not-yet-created) targets. _(M, needs index)_
- [x] **Unlinked mentions** — plain-text mentions of the note title that could become links, with one-click linkify. _(M, needs index)_
- [x] **Page preview / hover popover** — hover a wikilink to preview the target note (heading/block aware). _(M)_ (Wave 9: rendered scrollable card, delay + require-Ctrl settings; read-only, click title to edit)
- [x] **Embeds / transclusion** — `![[note]]`, `![[note#heading]]`, `![[image.png]]`, `![[file.pdf]]` rendered inline. _(L)_
- [x] **Block references** — `^block-id` anchors and `[[note#^id]]` links/embeds. _(M)_
- [x] **Aliases** — frontmatter `aliases:` honoured by wikilink resolution, quick switcher, graph. _(S, after properties)_
- [x] **Link autocomplete** — `[[` popup with fuzzy note search, create-new-note entry. _(M, with wikilinks)_
- [x] **Create note from unresolved link** — clicking a dangling `[[link]]` creates the note. _(S)_

### Properties, tags, structured data

- [x] **Properties (frontmatter) editor** — parse YAML frontmatter (after P0 preservation fix), typed fields (text/number/date/checkbox/list/tags), "Add file property" menu item works. _(L)_
- [x] **Properties view** — sidebar pane listing all properties in vault / current file. _(M)_ (Wave 9: counts/types, click filters to notes, click opens)
- [x] **Tags pane** — tag tree with counts, click to filter/search; nested tags `#a/b`. Ribbon button exists but is fake. _(M, needs index)_
- [x] **Inline tag parsing + autocomplete** — `#tag` in text recognised, coloured, clickable; `#` completion popup. _(M)_ (Wave 9: one shared scanner paints/indexes; completion landed Wave 3, verified)
- [x] **Bases (database views)** — Obsidian's `.base` files: table/cards/list/kanban views over note properties with filters, sorts, formulas. Big but now core Obsidian. Start with table view + filters. _(L)_ (Wave 5)
- [x] **Dataview-style queries** — if Bases is too big first, a query block (```query) listing notes by tag/property/folder. _(M)_ (Wave 5)

### Capture & daily workflow

- [x] **Daily notes (real)** — open/create today's note from ribbon/hotkey, configurable folder + date format + template; prev/next day navigation. _(M)_
- [x] **Templates** — insert template note with `{{title}}`, `{{date}}`, `{{time}}`, `{{date:FORMAT}}` variables; template folder setting; insert-command + hotkey. _(M)_
- [x] **Unique note creator** — timestamped/Zettelkasten ID notes in a chosen folder. _(S)_
- [x] **Note composer** — extract selection to new note; merge notes (merge exists; add extract + heading-aware split). _(M)_ (Wave 9)
- [x] **Random note** — open a random note (command + ribbon). _(S)_ (Wave 9, incl. from search results)
- [x] **Slash commands in editor** — slash menu exists in editor crate; ensure app exposes full set (callouts, templates, date/time, etc.) _(verify coverage)_. _(S)_ (Wave 8)

### Workspace & navigation

- [x] **Command palette (real)** — Ctrl/Cmd+P fuzzy command runner over a command registry; every action/menu item registered with name + hotkey. Ribbon button exists but is fake. _(M)_
- [x] **Command registry** — single source of truth for commands (palette, menus, hotkeys, ribbon all read from it). Prerequisite for palette + rebindable hotkeys + plugins. _(M)_
- [x] **Split panes** — split right/down (commands + editor/tab menus), draggable divider with persisted ratio (ui::split), per-pane tab strips, close/focus pane, layout auto-saved per vault. Still open: drag tabs between panes (ui::docking/ui::drag), nested splits. _(L)_
- [x] **Stacked tabs** — Obsidian's sliding tab stacks. _(M)_ — Wave 9: per-pane stacked mode (tabs dropdown/tab menu/editor menu/layers button/command), 440px sliding columns with spine (group colour/pin/dirty) + header + document, horizontal scroll, active column revealed on activation, persisted per vault/workspace. Gap: GPUI has no rotated text, so titles are in column headers, not on spines; column width fixed.
- [x] **Workspaces** — save/load/delete named layouts (panes, tabs, sidebars) per vault via switcher (ribbon/status/commands); live layout auto-saves write-through. _(M, after splits)_
- [x] **Pinned tabs** — pin tab so it can't be closed/replaced accidentally. _(S)_ — Wave 9: pin/unpin via tab menu, tabs dropdown, editor menu, command; pin indicator, no close button, close/close-all/close-others/close-to-right/close-pane refuse or skip pinned (close-all reports kept count), persisted per vault/workspace. Opening a note never replaces the front tab.
- [x] **Tab groups / colour** _(verify Obsidian parity need)_ — optional. _(S)_ — Wave 9: named groups, 8 colours, strip chip (name/colour/count), collapse/expand (active tab always visible), rename/recolour/delete editor (colour write-through), assign via tab menu/command (slides next to members), chip drag moves group, persisted per vault/workspace. Gaps: dragging a member out doesn't ungroup; one group per tab.
- [x] **Rebindable hotkeys** — settings UI to capture chords, conflict detection, persisted; hotkeys tab becomes real. _(M, needs command registry)_
- [x] **Quick switcher upgrades** — fuzzy ranking, headings (`#`), aliases, recent files, create-on-Enter for missing note. _(M)_ Wave 9: real Ctrl/Cmd+O modal (`switcher.rs`) — subsequence fuzzy ranking over title/aliases/path (not substring), `note#heading` + `#heading` rows that jump, frontmatter aliases searchable and shown, recents first on empty query (persisted per vault, write-through), create row + Shift+Enter create, Ctrl/Cmd+Enter new tab, Ctrl/Cmd+Alt+Enter split right, vault-relative paths, mixed types (.base/.canvas/.excalidraw.md/attachments). Entry snapshot on open from the vault index, capped ranking — no per-keystroke rescan.
- [x] **Search operators** — Obsidian query syntax: `path:`, `file:`, `content:`, `tag:`, `line:`, `section:`, `task:`, `task-todo:`, `task-done:`, regex `/.../flags`, negation, OR, grouping, exact phrase, property search `[key:value]`/`[key]`/`[key:]`. Ranked results with highlighted snippets, ↑/↓+Enter, context/sort toggles persisted. See `docs/search.md`. (Wave 6)
- [x] **Search & replace across vault** — with preview + per-file confirm. _(M)_ — Wave 9: dialog (Ctrl/Cmd+Shift+H + palette) reusing the find bar's matcher (plain/regex/case/whole-word, `$1` captures) and the search operators as an optional file filter (`path:`/`tag:`/`[key:value]`/`-path:`); preview grouped by file with before/after line context, per-file + per-match checkboxes, count summary; frontmatter and code (fences + inline) protected unless explicitly included; Apply re-verifies each file's preview hash, snapshots it to file recovery (`before vault replace`) before changing it, writes closed/clean files atomically, edits dirty buffers in place (one undo step, stays unsaved), and blocks conflicted/missing/drawing files. Gaps: preview scan is synchronous (capped 500 files/5000 matches, cap stated in dialog), no vault-wide undo (snapshot restore + per-note undo, stated in dialog), indented code blocks and `$$` math not protected, options are session-only like the find bar's.
- [x] **Bookmarks++** — bookmark headings, blocks, searches, folders, not just notes; bookmark groups. "Bookmark N tabs" menu item works. _(M)_ (Wave 9: per-vault store in `.mindvault/state.json`, legacy `bookmarked` migrated losslessly + mirrored, groups/rename/reorder/move-to, broken targets shown; see `docs/bookmarks.md`)
- [x] **File explorer upgrades** — drag-and-drop move, multi-select, folder note/index, manual sort order, show unsupported files toggle, excluded-files setting, auto-reveal active file setting. _(M)_ (Wave 9: drag-move files/folders/selection with link rewriting + conflict refusal, Ctrl/Shift multi-select with bulk bookmark/move/trash, folder notes, A→Z/Z→A/manual sort persisted, unsupported-files + auto-reveal + excluded-pattern settings honoured by scan/index/search/watcher. Gaps: folder click toggles+opens folder note (no chevron hit area); runtime-excluded note stays in memory until reopen.)

### Canvas & visual

- [x] **Canvas** — infinite board, `.canvas` JSON Canvas format (open standard): text cards, note embeds, images, web pages, groups, edges with labels/colours. Ribbon button exists but is fake. _(L)_ — Wave 4: bezel-canvas pane, explorer create/open, atomic JSON Canvas save + autosave/dirty guard, ribbon + palette commands, minimap. Gaps: pane not a tab, note cards show a text snippet (not live-rendered markdown), no web-page embed rendering, external `.canvas` edits not watched (save-time conflict refusal only).
- [x] **Slides** — present note split by `---` as slides, speaker view. _(M)_ — Wave 10: present mode split ---, speaker/overview, HTML+PDF export.
- [x] **Drawings** — "New drawing" menu items exist (dead): Excalidraw-style sketching saved as `.excalidraw.md`/SVG. _(L)_ — Wave 6: drawing pane (select/rect/ellipse/diamond/line/arrow/text/freedraw/eraser, pan/zoom, undo), Obsidian `.excalidraw.md` + bare `.excalidraw` + compressed-json read, unknown-field-preserving save, SVG/PNG export via excalidraw-render, `![[drawing]]` embeds, ribbon + palette commands, drawings-folder setting. Gaps: no rough.js hand-drawn look in editor (export has it), no resize handles/bindings/container text, Text Elements section not regenerated on save, compressed saves back plain.

### Editor core gaps

- [x] **Math rendering** — `$inline$` and `$$block$$` LaTeX (KaTeX-compatible). No math support at all currently. Native Rust renderer or bundled engine — decide early. _(L)_ — Wave 7: native Rust engine (decision documented in `crates/markdown/src/math.rs`: no Bezel math, no webview, no TeX shell-out), KaTeX-subset parser (fracs/roots/scripts/Greek/operators/delimiters/accents/environments/text/font variants/colour), display math painted as GPUI flex layout, inline as typeset Unicode, caret reveals TeX source, parse errors show source + named error, round-trip byte-preserving (currency stays prose), Settings → Editor → Render math write-through, insert commands + slash row, HTML export `\(…\)`/`\[…\]`. Gaps: inline is linear Unicode (no stacked fracs in a line), no macros/`\href`/`\includegraphics` (honest errors), delimiter sizing heuristic, display-among-words linearized with wash.
- [x] **Footnotes** — parser explicitly drops footnotes/reference links (crates/markdown parse docs). Support `[^1]` + definitions + footnotes pane. _(M)_ — Wave 7: `Mark::FootnoteRef` + `BlockKind::FootnoteDefinition` (multi-paragraph/list/fence continuations nest one indent in), click jumps ref→definition, typed `[^1]`/`[^1]: ` create them in live preview, HTML/source highlighting. Gap: no footnotes pane yet (`Doc::footnote_references` is the API for it); refs paint as `[^label]`, not superscript.
- [x] **Reference-style links preserved** — currently not carried through parse/serialize; round-trip must not lose them. _(M)_ — Wave 7: full/collapsed/shortcut links and images keep spelling, label, URL and title (`LinkTarget`/`Reference`); definitions are `BlockKind::LinkDefinition` blocks standing where written, used or not; inline titles preserved too. Canonical forms round-trip byte for byte. Gap: duplicate definitions keep only the first (CommonMark's winner); empty inline title `""` not carried at the use.
- [x] **Raw HTML handling** — safe subset renders (details/summary foldable, kbd, sub/sup, u, mark, br, safe a/img, div/section/blockquote containers around markdown); unknown/script/style/iframe preserved verbatim, painted inert, never executed, stripped from HTML export. Gaps: HTML blocks atomic (edit in source mode), inline style/class not painted, HTML tables paint as text lines, CLI HTML export still pulldown-direct (no %%/callout handling). See `docs/callouts-html.md`. (Wave 7)
- [x] **Obsidian comments** — `%% hidden %%` inline and block, hidden in preview, dimmed at the caret, literal content, preserved on save, omitted from HTML export. (Wave 7)
- [x] **Highlight `==text==`** — Custom marks registry existed but the app never registered it; now registered + painted in `NotesApp::init`, `<mark>` reads as the same mark. (Wave 7)
- [x] **Callouts: Obsidian syntax** — `[!type] Title`, foldable `[!note]-`/`+` (view-state fold, chevron), custom types preserved with label/icon/colour fallback, Obsidian type set + aliases, slash-menu rows, typing promotion, foldable exports as `<details>`. Gaps: fold state keyed by block index (not persisted), title is plain text (no inline formatting). (Wave 7)
- [x] **Find & replace in note** — "Find..." currently focuses vault search; "Replace..." is dead. In-document find bar with highlight, next/prev, replace/all. _(M)_
- [x] **Heading folding** — fold/unfold sections in editor; fold all/unfold all commands. _(M)_ Wave 7: chevrons on hover/caret/folded, ellipsis pill, Toggle fold / Fold all / Unfold all / Fold more / Fold less commands (unbound by default like Obsidian, rebindable), Settings → Editor Fold heading/Fold indent toggles write-through, folds persisted per note in `.mindvault/state.json`. Source mode does not fold (blocks view only).
- [x] **List folding + indent guides** — fold nested lists; show indent guides. _(M)_ Wave 7: indent folding for nested lists/continuations, Show indentation guides toggle (Obsidian Editor settings), caret motion skips hidden blocks.
- [x] **Table editor** — add/remove row/column, move row/column, sort by column, tab navigation, alignment controls. Tables render; editing depth _(verify)_. _(M)_
- [x] **Task management** — Wave 14 verified + closed: toggle-checkbox hotkey (primary-L), emoji due/priority syntax + create/edit dialog (W3/W5), and the missing global view: right-sidebar Tasks tab + `show-tasks` command grouping Overdue/Today/Upcoming/No due date/Done (`tasks::global_sections`, tested; screenshot `wave14-shots/tasks-global.png`).

---

## 🟡 P2 — Editor polish & secondary features

### Writing experience

- [x] **Vim mode** — modal editing in editor crate; big Obsidian power-user feature. _(L)_ — Wave 7 subset (see **Vim mode (subset)** below): normal/insert/visual, motions/operators/counts, status-bar indicator, Settings toggle; not full Vim (no macros/registers/ex commands).
- [x] **Spellcheck** — underline + suggestions, dictionary selection, ignore list. _(M)_ — Wave 7: wavy underlines in live preview (Bezel `Annotation::Misspelled`), right-click suggestions + ignore, bundled offline en_US/en_GB dictionaries via `spellbook`, Settings → Editor toggle/dictionary (global, write-through, on by default), per-vault ignore list. Gaps: English only, source mode unchecked, no grammar.
- [x] **Typewriter / focus mode** — centred caret line, dim unfocused paragraphs. _(M)_ (Wave 8)
- [x] **Readable line length setting wired** — toggle exists in menu; settings row is decorative and hardcoded. Unify. _(S)_ (Wave 8)
- [x] **Line numbers in source mode** — settings row exists (planned). _(S)_ (Wave 8)
- [x] **Strict line breaks setting** — settings row exists (planned); parser must honour. _(M)_ (Wave 8)
- [x] **Font settings** — editor/reading/monospace font family + size, zoom (Ctrl +/-/0) persisted. _(M)_ (Wave 8)
- [x] **Tab/indent settings** — tab width, indent with tabs/spaces, auto-pair brackets/quotes toggle. _(S)_ (Wave 8)
- [x] **Auto-pair markdown** — typing `**`, `[[`, `==`, `$` inserts closing pair, selection wrapping. _(M)_ (Wave 8)
- [x] **Smart lists** — Enter continues/renumbers, Tab/Shift-Tab indent, task continuation. _(verify current behaviour)_ _(S)_ (Wave 8)
- [x] **Paste URL over selection → link**; paste markdown/HTML rich text conversion. _(M)_ (Wave 8)
- [x] **Drag-and-drop blocks** — reorder paragraphs/lists by handle; drag files from explorer into editor as links/embeds. _(M)_ (Wave 8)
- [x] **Multi-cursor / column selection** _(verify editor crate support)_. _(M)_ (Wave 8)
- [x] **Word count goals / selection stats** — status bar has words/chars; add selection count, reading time, goal progress. _(S)_ (Wave 8)
- [x] **RTL / complex script support** — bidi text, IME correctness audit. _(M)_ (Wave 8)
- [x] **Emoji picker** — `:` shortcode autocomplete. _(S)_ (Wave 8)
- [x] **Insert date/time commands** with format setting. _(S)_ (Wave 8)

### Reading & rendering

- [x] **True reading view** — menu toggles Blocks mode as "Reading view"; add a real read-only rendered mode distinct from live preview, per-tab mode memory. _(M)_ — Wave 10: read-only rendered mode, per-tab persisted, Ctrl+E.
- [x] **PDF viewer** — open PDFs in-app (attachments), page nav, text selection, `![[file.pdf#page=3]]` embeds. _(L)_ — Wave 10: hayro raster viewer, thumbs/search/copy text, ![[pdf#page]] embeds. No drag selection.
- [x] **Image viewer** — zoom/pan image files, EXIF info. _(M)_ — Wave 10: zoom/pan/EXIF/prev-next.
- [x] **Audio/video playback** — play embedded media; audio recorder core-plugin parity (record → attachment). _(M)_ — Wave 10: ffplay player UI waveform/seek/speed, recorder via arecord/parecord/ffmpeg.
- [x] **Web viewer** — open URLs in an in-app tab (Obsidian core plugin). Needs webview decision. _(L)_ — Wave 10: reader-mode (Linux no WebView, decision doc), cache, clip to note.
- [x] **Link preview cards** — bookmark blocks exist; ensure hover/fetch works offline-first and caches. _(verify)_ _(S)_ — Wave 10: OG fetch cache-first offline, hover/bookmark cards.
- [x] **Print** — print note / export HTML (single file + whole vault static site). _(M)_ — Wave 10: PDF->lp or viewer fallback, palette command.
- [x] **Export formats** — DOCX/ODT via pandoc detection, plain text, copy as HTML/rich text. _(M)_ — Wave 10: HTML single, vault site+search, DOCX/ODT pandoc, text, copy HTML/plain.
- [x] **Importers** — Notion, Evernote, OneNote, Bear, Apple Notes, Google Keep, Roam, Markdown folder, Zotero (Obsidian Importer parity). Start with generic markdown + Notion zip. _(L)_ — Wave 10: markdown/Notion/Evernote/Bear/Roam/Keep/Zotero dry-run wizard, never overwrite. OneNote/Apple pending.

### Organisation helpers

- [x] **Calendar view** — month view over daily notes, click to open/create. _(M)_
- [x] **Kanban boards** — markdown-backed boards (or via Bases kanban view). _(M)_ (Wave 5)
- [x] **Outline upgrades** — click scrolls (verify), fold in outline, search outline, current-heading highlight. _(S)_ (Wave 9)
- [x] **Backlinks in document** — embedded backlinks section at note end (menu item currently just opens pane). _(M)_ (Wave 9: linked+unlinked, collapsible, toggle setting/menu/command)
- [x] **Tag rename/merge** across vault. _(M)_ (Wave 9: preview+confirm, frontmatter+inline, nested, dirty-safe)
- [x] **Orphan / dead-end reports** — notes with no links in/out, broken-link report, duplicate-title report. _(M, needs index)_ (Wave 9: copy/export as note, create-missing)
- [x] **Vault statistics** — note/word/link/tag counts, growth chart. _(S)_ (Wave 9: growth by file mtime month)

### Settings completeness (Obsidian has deep settings; MindVault has ~3 real toggles)

- [x] **Files & links settings** — Wave 11 settings worker: dedicated tab (default file, focus new tabs, new-note location/folder, attachments/drawings folders, wikilink-vs-Markdown + path style wired into `[[` insertion and explorer drags, auto-update-links toggle, show-all-file-types, excluded files, confirm-delete, delete-attachments ask/always/never with orphan computation, system-trash only). Original: — default location for new notes, attachment folder, link format (wikilink vs markdown, relative vs absolute), auto-update links toggle, excluded files, detect all file extensions. _(M)_
- [x] **Editor settings** — Wave 11: default view + default editing mode, inline title, properties-in-document (visible/source/hidden), editing-mode status toggle, plus pre-existing readable length/strict breaks/folding/line numbers/spellcheck/auto-pair/vim. Original: — default editing mode, live preview on/off, readable line length, strict line breaks, properties display, fold heading/indent, line numbers, spellcheck, auto-pair, vim. _(M)_
- [x] **Vim mode (subset)** — Wave 7: normal/insert/visual, hjkl/wbe/0^$/gg/G, counts, dd/yy/p/P, operator+motion, u/ctrl-r, status-bar mode indicator, Settings → Editor toggle (default off, write-through). Gaps in `docs/vim.md` (no ex/search/text-objects/macros).
- [x] **Appearance settings** — Wave 11 order/toggles; Wave 14 closed the remainder: native menus = macOS menu bar installed (`commands::install_menus`, Linux/Windows in-app chrome by design), translucent window = Glass themes + opacity slider, plus system accent toggle (Settings → Appearance → Platform). Original: — base theme, accent colour picker, font sizes, zoom, ribbon toggle, tab title bar, native menus, translucent window. _(M)_
- [x] **Core plugins toggles** — Wave 11: 27-module registry with toggles + gear jumps; disabled modules lose palette rows, ribbon buttons, pane opens, and command execution (notice names the module). Page preview/Git drive their dedicated toggles. Original: — enable/disable each core feature module (graph, canvas, daily, templates…) once they exist as modules. _(M)_
- [x] **About / updates** — Wave 11: real version, last-startup time, global/per-vault config paths with open-folder, no HW-accel-toggle rationale. Wave 14: check-for-updates button + live status wired to the auto-updater, embedded `CHANGELOG.md` view (Unreleased + 0.0.1; version read from the build, ready for the 0.0.2 bump). Original: — real version, check-for-updates, changelog. _(S)_
- [x] **Settings search** — Wave 11: cross-tab search over a tested registry (every tab covered, titles unique per tab, core plugins searchable by name); narrow windows keep the field atop the content. Original: — search box exists in modal; verify it filters all tabs, not just hotkeys. _(S)_
- [x] **Per-vault settings UI** — Wave 11: "This vault" / "All vaults" scope pills on groups, General explainer row + open `.mindvault`, About config locations; Files & links/Canvas-folder/templates/linter/plugins write per vault, the rest globally. Original: — after `.mindvault/` config move (P0). _(M)_

---

## 🔵 P3 — Ecosystem, extensibility, distribution

### Plugin system (Obsidian's moat — decide strategy early)

- [x] **Plugin API design doc** — `context/plugin-api.md` (Wave 6): QuickJS via rquickjs chosen over WASM/dylib (JS authors, tiny embed, gpui-shell pattern without the M0 crate); capability model, sandbox, GPUI Kit decision input (stay Bezel).
- [x] **Plugin host v1** — Wave 6: `<vault>/.mindvault/plugins/<id>/` manifest+main.js, per-plugin QuickJS runtime, commands (palette), ribbon, host-rendered settings, markdown post-processors + fence handlers, example plugin. Editor extensions/panels are v2 (declarative element protocol first).
- [x] **Plugin registry / browser** — discover, install, update, enable/disable, safe mode. _(L)_ Wave 12: Settings → Community plugins browser over a user-configured registry index URL (no default registry hosted yet) with search + capability chips + update badges; install from registry / https .zip URL / local folder / local .zip / example, staged atomic swap, manifest validation shared with discovery, provenance-persisted per-plugin update, two-click uninstall (folder + keychain secrets + decisions), fresh installs disabled, updates keep enable and intersect grants. See `context/plugin-api.md` §11. Gaps: hosted default registry, package signatures, `min_app_version` enforcement.
- [x] **Obsidian plugin compatibility layer (subset)** — Wave 12: feasibility record in `context/obsidian-compat.md` (full unmodified = DOM/Electron/CM6 emulation, not viable in the sandbox); subset shim shipped in the QuickJS host (`obsidian_shim.js`): commands/ribbon/notices/code-block processors/saved data/settings capture/vault markdown IO, synthesized declared permissions shown pre-enable, async onload via microtask pump. Import-time classification: built-in equivalent / shim candidate / not compatible with named blockers. Gaps: DOM/views/editor extensions/network/status-bar, 1 MiB bundle cap. Original: — run Obsidian's JS plugins unmodified (huge effort, huge payoff; others are attempting this). Evaluate feasibility spike first. _(L)_
- [x] **Theme system for users** — Wave 12 (`muse/wave-12-themes`): JSON theme files in `<vault>/.mindvault/themes` + `~/.config/mindvault/themes` (custom-theme export shape + metadata + exact token map), browser with preview swatches, install-from-file, enable/disable, vault-shadows-global, live reload. No marketplace/install-from-repo (honest scope in `docs/themes.md`). _(M)_
- [x] **CSS snippets equivalent** — Wave 12: `.css` files in `.mindvault/snippets` + global snippets folder, per-snippet enable/disable write-through, documented variable/selector subset mapped to theme tokens (unsupported pieces warn per snippet), live reload via watcher. Not a CSS engine — subset + gaps in `docs/themes.md`. _(M)_
- [x] **Custom hotkey profiles / import Obsidian config** — Wave 12: Settings → Migration dry-run import of `.obsidian/` (app/appearance/hotkeys/core-plugins/daily+periodic/templates/bookmarks/community-plugin inventory) with per-item mapped/partial/not-imported report (saveable as markdown), apply write-through, hotkeys land as a named profile with the outgoing bindings saved first; profiles switch/save/delete/export (MindVault JSON + Obsidian hotkeys.json)/import. Workspaces, CSS themes/snippets honestly not imported (see `context/obsidian-compat.md`, `docs/migration-from-obsidian.md`). Original: — migrate `.obsidian/` settings, hotkeys, bookmarks, workspaces. _(M)_

### Sync, publish, mobile

- [x] **Sync strategy** — Wave 12: opt-in git auto-commit/pull/push intervals, conflict UI keep-mine/theirs/both, status bar; E2E service design in `context/sync-design.md` (not built). _(L)_
- [x] **Publish** — static site export of vault (graph, search, backlinks) deployable anywhere; hosted publish later. _(L)_ Wave 12: Publish dialog (vault/folder/selected, `publish: false` gate) + CLI `publish`, backlinks, graph.html/json, search-index.json+search.js, light/dark themes, preview server; docs/publish-uri.md.
- [ ] **Mobile apps** — iOS/Android native still open (GPUI: iOS experimental, no Android; see `context/mobile.md`). Wave 12 shipped the read/capture companion: `mindvault mobile` PWA over LAN with pairing token, capture → `Inbox/`. _(L)_ Wave 14 re-scope (not ticked): see `context/mobile.md` — no native on Bezel fork; Kit spike first if revisited.
- [x] **Web version (MVP)** — Wave 12: single-file offline web-app export (list/search/edit/preview/localStorage) + standalone WASM markdown spike verified under Node (226KB, not yet embedded). Full GPUI→WASM rejected with evidence in `context/web.md`. _(L)_
- [x] **CLI** — headless commands: search, create note, daily note, export, graph stats (Obsidian CLI parity; great for scripts/agents). _(M)_
- [x] **URI scheme** — `mindvault://open?vault=...&file=...`, `mindvault://new`, daily-note URI for automation. _(M)_ Wave 12: open(+heading/block)/search/daily/new(+content/append), x-callback-url params + callbacks, Linux .desktop registration (`mindvault uri --register`); macOS/Windows + single-instance honestly deferred in docs/publish-uri.md.

### Packaging & platforms

- [x] **CI** — GitHub Actions fmt/clippy/unwrap-ratchet + build/test matrix Linux/macOS/Windows, cargo audit workflow, Dependabot (bezel-gpui pinned ignored). Wave 6; first hosted run after push verifies macOS/Windows. _(M)_
- [ ] **Release builds** — Linux AppImage/deb/rpm/Flatpak, macOS dmg (signed+notarized), Windows installer; auto-update. _(L)_ Wave 15: AppImage/rpm/Flatpak/unsigned Windows installer added non-blocking in CI; still open for signed+notarized macOS dmg (Apple certs) + first CI pack proof.
- [x] **macOS/Windows QA (static+CI)** — Wave 12: `platform.rs` centralised per-OS answers, 11 cfg bugs fixed (Windows home/config, PowerShell terminal, mac traffic-light inset + native menu), CI matrix verified. Real-hardware pass + CI mac/win confirmation pending. See `context/platform-qa.md`. _(M)_
- [x] **Crash reporting (opt-in, local-first)** — panic hook writing local crash log + "copy diagnostics" button; no telemetry by default. _(M)_ Wave 13: `diagnostics.rs`, opt-in off by default in General → Advanced, About → Diagnostics (log/crash locations, open log folder, copy diagnostics); see `context/error-handling-audit.md`.
- [x] **Accessibility audit** — screen reader tree (a11y requested in new-window code), keyboard-only flows, focus visibility, contrast in all 29 themes. _(M)_ Wave 11 (muse/wave-11-a11y): catalog controls/settings switches/diff-history named in ui::automation tree (+test), focus traversal installed, Reduce motion setting, ACCESSIBLE ink shipped (muted ≥4.5:1, faint ≥3:1); audit in context/wave11-a11y-motion-diff-audit.md. Deferred: per-control tab stops for all div-buttons, OS reduced-motion detection.
- [x] **Docs site + help** — Wave 14: `docs/` is the help site (GitHub-rendered) with help index (`docs/README.md`), user guide, keyboard-shortcut reference generated from the command registry (50 bound / 224 commands), and expanded migration-from-Obsidian guide; ribbon Help + F1 dialog links to all four. Original: — user docs, keyboard shortcut reference, migration-from-Obsidian guide; ribbon Help button points here. _(M)_
- [x] **README refresh** — layout, features, license note, screenshots are stale. _(S)_ Done pre-v0.0.1: examples + one compressed hero image, install one-liners. Wave 14: deduplicated Install section, 224/242 + v0.0.2-upcoming status, docs links, CLI example fixed to real `--format` syntax.
- [x] **Internationalisation** — Wave 14: string-extraction framework (`app/src/i18n.rs` + `app/locales/{en,bn,es,de}.toml`, 158 strings, English fallback, placeholders/plurals, coverage test), language setting (System/en/bn/es/de, persisted, live repaint) wired into settings nav/headers, About, ribbon + window tooltips; locale date/time/number/percent formats (bn lakh grouping + Bengali digits). Long-tail surfaces extract key-by-key from here; see `docs/i18n.md`. Original: — string extraction + translations; date/number formats. _(L)_

### Engineering health

- [x] **Tests for app/** — only pdf_export has tests; app.rs (4k lines) has none. Unit tests for save/rename/delete/search/backlinks; GPUI integration tests with shot example. _(M)_ Wave 13: 745 app tests (save/rename/delete/search/backlinks/diagnostics/data-safety), shot integration hooks per feature.
- [x] **Visual regression tests** — golden PNGs from `shot` example per theme/mode in CI. _(M)_ Wave 14: `script/visual-regression.py` (stdlib PNG codec, fixed fixture vault, perceptual diff: changed-%/mean-abs/average-hash with lavapipe-variance tolerance) + 6 committed goldens (dark/light/dark-glass/light-glass/palette/search, `script/visual-regression-goldens/`) + `.github/workflows/visual-regression.yml` (PR + manual check/generate, diff artifacts). Same-machine re-render byte-identical 6/6; first GitHub run still calibrates cross-machine tolerance.
- [x] **Split app.rs** — 4,050-line god file: extract vault, explorer, search, menus, persistence modules. Do before P1 features land in it. _(M)_ Wave 7: 19,250 → 2,245 lines, 14 mechanical `impl NotesApp` submodules under `app/src/app/`; see context/architecture-wave7.md.
- [x] **Stable note identity** — notes referenced by Vec index everywhere (tabs, history, bookmarks, menus); deletions renumber the world. Move to stable IDs (path or UUID) before graph/canvas/splits multiply references. _(M)_ Wave 7: session-scoped `NoteId` for tabs/history/bookmarks (+pending focus/close guard/split editor); index-keyed open/dirty/conflicts/missing/autosave are the documented next step. See context/architecture-wave7.md.
- [x] **Performance budgets** — 10k-note vault startup/search/graph timings in CI; virtualised explorer (verify), incremental index. _(M)_ Wave 13: CI `perf-10k` (L2 CLI startup/scan+index/search budgets) + `script/stress.py perf` (graph shot, idle CPU, footprint); explorer verified virtualised (`ui::list::virtual_list`, navigator capped); incremental index unit-proven (one-edit re-tokenise only). Numbers: docs/benchmarks.md.
- [x] **Error handling pass** — replace silent `let _ =` on IO with surfaced errors + logging (`tracing`), log file location in settings. _(M)_ Wave 13: `let _ =` 233→175 (rest CLI/MCP stdout, test teardown, non-IO), tracing file log with rotation, status-bar errors logged; audit in `context/error-handling-audit.md`.
- [x] **Fuzz markdown round-trip** — parse→serialize→parse fixed-point fuzzing; data-loss bugs hide here (see frontmatter, footnotes). _(M)_ Wave 7: seeded structured+mutation harness in CI (`markdown-fuzz` job); fixed wikilink-alias escape growth, blank-line delimiter drift, block-marker over-escape. Known one-step normalisations at 15k mutation cases documented in the harness.
- [x] **Dependency audit** — cargo audit CI + Dependabot + context/bezel-sync-process.md (pinning, monthly upstream check, sync procedure). Wave 6. _(S)_

---

## ★ Better than Obsidian — differentiators to lean into

Obsidian is Electron; MindVault is native Rust/GPUI. Win on speed, safety, and git.

- [ ] **Instant everything** — publish benchmarks: cold start, 10k-note vault open, search latency, graph render vs Obsidian. Keep them in CI so it stays true. _(M)_ Wave 13: docs/benchmarks.md published with VM debug numbers + CI budgets keeping them true; still open for laptop/release numbers and a same-vault Obsidian comparison (not claimed until measured). Wave 14: L0/L1 gate re-run on contended VM (debug, all budgets pass, RSS unchanged vs Wave 13) and published in docs/benchmarks.md; release profile not measured that run.
- [x] **Git-native vault** — already ahead: status badges + history diff. Add: commit from app, branch switcher, stash, blame view, "time machine" scrub through note history, auto-commit snapshots. Obsidian needs community plugins for a fraction of this. _(M)_ — Wave 13 (`muse/wave-13-gitnative`, detail in `context/git-native.md`): commit dialog with staged-only / all-vault-changes scope, branch switcher with dirty guard (stash & switch / switch anyway / cancel), stash push/pop/apply/drop/list (vault-scoped, drop confirms), history pane Diff/Time-machine/Blame faces (scrub slider + read-only preview + restore-with-snapshot; blame gutter, click-to-commit), auto-commit snapshots opt-in per vault (off default, on-save debounced / interval). Commands: `git-time-machine`, `git-blame`, `git-stash`.
- [x] **Mermaid first-class** — full native renderer already; add live diagram editor, export SVG/PNG, diagram gallery. No plugin needed, works offline. _(M)_ — Wave 10: live editor, gallery 33 types, SVG/PNG export.
- [x] **PDF export quality** — already strong options; add batch export, book/booklet mode, custom Typst/LaTeX templates. _(M)_ — Wave 10: presets, batch folder/vault, book mode contents+bookmarks.
- [x] **Glass/native window chrome** — Glass themes (translucent window, compositor blur where supported) + Wave 14 system accent: KDE kdeglobals / GNOME accent-color / macOS AppleAccentColor / Windows DWM parsers in `platform.rs` (tested), toggle in Settings → Appearance → Platform, user-theme accent token still wins.
- [x] **Local-first AI (optional, offline)** — embeddings over vault for semantic search / related notes, fully on-device; no cloud, no account. Obsidian needs plugins + API keys. _(L)_ — Wave 13: on-device signed hashing TF-IDF embeddings (384-dim, unigrams+bigrams+trigrams, no bundled neural model and no network — honest lexical relatedness, not synonym semantics), Related tab + ribbon + command with score/shared terms, incremental sync (hash-gated re-embed), persisted index in `.mindvault/local-ai-index.json` (hashes/term counts, never note text), Settings → General toggle write-through. See `docs/local-ai.md`. Gaps: no true semantic model yet (API seam ready), English stemming only.
- [x] **Semantic search + auto-tagging suggestions** on top of local embeddings. _(M, after above)_ — Wave 13: on-device TF-IDF/cosine (`semantic.rs`, documented swap-in API for the dense-embedding backend), AI panel Semantic/Tags tabs, accept/reject only.
- [x] **Data-safety guarantees as a feature** — atomic saves, snapshots, trash, conflict UI, round-trip fuzzing; market "your notes are just files, and we never eat them." _(M, mostly P0)_ Wave 13: context/data-safety.md 8 guarantees each test-backed + Settings→About Data safety live snapshot status; snapshot-before-overwrite + trash/atomic export gaps fixed.
- [x] **No account, no subscription, open formats** — `.canvas` JSON Canvas, `.base`-compatible, plain markdown; import/export without lock-in. Say it loudly. _(S)_ Wave 13: stated in data-safety doc/About; plain-files survival test. Wave 14: loud README section + user-guide/help-index statements.
- [x] **Keyboard-first power UX** — command palette + rebindable everything + vim mode + which-key style chord hints. _(M)_ Wave 11: hold-Ctrl/Cmd which-key panel (registry truth) + `ui::pending` mounted, Tab traversal mounted on root frame, modal Tab traps, Esc stack complete, focus rings contrast-floored ≥3:1 all themes.
- [ ] **Multi-window done right** — Wave 13: verified per-window reload (scan+index rebuild+own watcher); now one shared vault hub per vault (window registry, single watcher with promotion, instant save/create/delete/rename broadcast, live dirty-buffer mirroring/seeding, shared index snapshot+delta replay, active window owns global wikilink/task hosts). Still open: notes/folders vectors + editor Documents remain per-window replicas (mirror reload resets receiving undo/caret). See `context/multi-window.md`. Original: — new-window exists; make windows share one vault model/index instead of reloading vault per window _(verify current behaviour)_. _(M)_
- [x] **Plugin safety story** — Wave 6: sandboxed QuickJS (not WASM; see design doc), declared ∩ granted permissions enforced per call, disabled by default, network off + no network API in v1, safe mode, memory/stack/deadline limits, note-embedded JS never evaluated.
- [ ] **Battery/memory footprint** — measure and publish; native app should idle in tens of MB, not hundreds. _(S)_ Wave 14: measured + published (`context/footprint.md`, docs/benchmarks.md): parked idle CPU 0.00% of one core, but idle RSS 212–228 MiB (VM, debug + lavapipe) — hundreds, not tens, so the item stays open until a release build on real hardware proves otherwise.

---

## Suggested order of attack

1. **P0 data safety** (frontmatter, autosave, watcher, trash, error surfacing) — trust first.
2. **Vault index + stable note IDs + split app.rs** — architecture that everything else stands on.
3. **Wikilinks + link updating + command palette/registry** — the Obsidian feel.
4. **Graph, tags, properties, daily notes, templates** — the visible parity wins (ribbon buttons already promise them).
5. **Canvas, Bases, splits/workspaces, math** — the big-ticket parity items.
6. **Settings completeness, search operators, find/replace, spellcheck, vim** — daily-driver polish.
7. **CI, packaging, docs, plugin design** — make it shippable and extensible.
8. **Differentiators** throughout: git, mermaid, performance, local AI.

---

## Built-in extension features (popular Obsidian plugins, native)

Direction: top community plugins become built-in features, format-compatible
with existing vaults. See notes/mindvault-extensions-gpui.md.

### P1
- [x] **Calendar pane + periodic notes** — month view, daily/weekly/monthly/quarterly/yearly notes with templates (Calendar + Periodic Notes parity). _(M)_
- [x] **Advanced table editing** — cell nav, auto-format, row/column ops, sort, CSV (Advanced Tables parity). _(M)_
- [x] **Quick capture** — capture to note/heading/template with prompts + hotkeys (QuickAdd parity). _(M, needs command registry)_
- [x] **Tasks** — emoji format (📅⏳🛫✅🔁 + priorities), recurrence spawning, ```tasks queries (W3/W5, tested in `tasks.rs`), Wave 14 global tasks view (right-sidebar tab, due buckets).
- [x] **Dynamic templates** — Templater-compatible `<% tp.* %>` subset, prompts, cursor placement; clean-room, no AGPL code. _(M)_
- [x] **Dataview DQL** — ```dataview LIST/TABLE/TASK/CALENDAR, inline fields, inline expressions over vault index. _(L, with Bases)_ (Wave 5)
- [x] **Kanban boards** — Kanban-plugin markdown format, drag cards/columns. _(M-L)_ (Wave 5)
- [x] **Git panel** — stage/commit/pull/push, auto-commit opt-in, branch switcher (Git plugin parity). _(M)_ Wave 6: left-sidebar source-control panel (git CLI backend) — staged/unstaged/untracked/conflicted lists (virtualised), stage/unstage/discard-with-confirm, commit dialog, pull/push never forced with git errors surfaced, branch switcher (Bezel combobox) + create branch, ahead/behind, merge/rebase conflict state with abort, per-file working diff (split/unified, capped with notice) + version-history entry and restore-with-confirm (pre-restore snapshot), auto-commit opt-in per vault (off/on-save/interval, Settings → General, write-through). Commands + ribbon toggle.
- [x] **Ranked search** — fuzzy + BM25 over the vault index (tantivy evaluated and rejected: ~30 crates + segment store, still no Obsidian operators; see `docs/search.md`), prefix matching, PDF text extraction (dependency-free FlateDecode + text operators; encrypted/scanned/CID-font PDFs are name-only), incremental + persisted index (`.mindvault/search-index.json`, watcher-driven). CLI + MCP search share the engine. (Wave 6)

### P2
- [x] **Commander** — pin commands to ribbon/titlebar/statusbar, macros. _(S-M, needs registry)_ — Wave 11: pins on ribbon (8) / titlebar (6) / status bar (6) / palette (12), managed in Settings → Hotkeys (R/T/S/P toggles, reorder, unpin, write-through global state, legacy ribbon pins migrated + mirrored); macros (≤12 × ≤8 steps, no nesting, validated) run from the palette. Honest limit: macro steps run immediately in order — a dialog-opening step does not pause the macro. Detail: `context/wave11-command-surfaces.md`.
- [x] **Formatting toolbar** — toggleable editor toolbar (Editing Toolbar parity). _(S)_ — Wave 11: block label + H1–H3 / bold / italic / strike / highlight / underline / code / bullet / numbered / task / quote / wikilink / embed, lit from Bezel editor `Formatting`, runs registered formatting commands; toggle in note menu, Settings → Editor and palette (persisted, on by default); hidden in reading view, disabled-with-reason in source mode.
- [x] **Icons** — per-file/folder Lucide icons + colors (Iconize parity). _(S-M)_ Wave 5: ui::icon_picker overlay from explorer context menus (notes/folders/attachments), colour swatches, folder inherit-to-contents, persisted per-vault in .mindvault/state.json, rename follows.
- [x] **Linter** — format-on-save rules for YAML/headings/spacing. _(M)_ Wave 6: built-in `linter.rs`, per-vault config in `.mindvault/state.json`, Settings → Linter with a toggle per rule (YAML title/date/tags, heading spacing/capitalization, blank lines around headings/lists/code, trailing spaces, multiple blank lines + max, ordered-list renumber, emphasis style, file name ⇄ first heading); format-on-save opt-in (off by default), Lint current file + Lint whole vault commands; frontmatter byte-exact except intended YAML edits, code/math untouched, idempotent (tested), kanban boards skipped. Screenshot `SHOT_LINTER=1`.
- [x] **Mind map view** — heading tree map, click-to-jump, export. _(M)_ — Wave 10: heading tree, wikilink toggle, SVG/PNG export.
- [x] **Chart blocks** — ```chart YAML → native charts; query-fed later. _(M)_ — Wave 10: chart YAML bar/line/pie/doughnut/scatter native+SVG/PDF.
- [x] **Drawing (Excalidraw-compat)** — render/edit `.excalidraw.md` scenes, SVG/PNG export, embeds. _(L, after Canvas)_ — Wave 6, see Drawings above.
- [x] **Theme settings UI** — Style Settings-style sliders/colors in Settings → Appearance (tint/accent/radius/font/line-width + colour pickers, saved themes). Theme-*declared* controls remain future work. _(M)_
- [x] **Navigator explorer mode** — folder tree + note list with previews. _(M)_ — Wave 11 nav: Tree/Navigator segmented switch in explorer header + Settings → General + palette command, per-vault write-through (`explorer_mode`), folder counts, note previews from live buffer/index, empty-folder state.

### P3 / evaluate
- [ ] **GPUI Kit migration spike** — official gpui 0.3 + gpui-component/base/shell vs bezel-gpui fork; measure breakage before Bases/dock work. _(M spike)_ Wave 6 decision input in `context/plugin-api.md` §7: stay on Bezel (Bases/dock/canvas/terminal already landed there; gpui-shell is M0); compile-against-Kit spike only if Bezel stalls or AccessKit blocks release. Wave 14 re-scope in `context/mobile.md` (not ticked).
- [x] **Extension system** — Wave 6: own QuickJS host on rquickjs (gpui-shell pattern), capability-gated. DataviewJS-class note JS still never runs; plugin fence handlers/post-processors cover the extension use case.
- [x] **AI panel (BYO key)** — chat over vault, local-first options. _(L, product decision)_ — Wave 13: Settings → AI (endpoint/model, key in OS keychain only, off by default), chat with retrieved semantic context named in-panel, honest disabled/no-key states.
- [x] **Remote sync targets** — Wave 12: WebDAV + S3 (SigV4) three-way manifest sync, dry-run preview, keychain secret, deletes→trash. Gaps: remote conflicts reported not in-dialog resolvable, no multipart >100MB. _(L)_

---

## Phase: platform, polish & performance (MD, 2026-12-21)

Each feature below is tested one by one **visually** (screenshot per feature)
before being ticked. Bezel-first: check Bezel docs/repo and vendored crates
before building anything from scratch — reuse existing components.

- [x] **Theme configuration** — Settings → Appearance custom-theme editor: Brand tint/accent hue+strength sliders + base-colour presets, exact accent/background/text via `ui::color::ColorPicker`, corner radius, font size, line width; named save/load/delete, JSON import/export, reset to family default; live preview, write-through persisted in global state (with `theme_name`). Screenshot-verified (`SHOT_THEMES=1`).
- [x] **MCP server for the app** — separate `mindvault-mcp <vault>` binary (stdio JSON-RPC; initialize/tools/list/tools/call) so the app CLI owns `mindvault …`; per-vault capability toggles in Settings → General (off by default, read/write split, write-through to `.mindvault/state.json`, revocation live); tools search_notes/read_note/create_note/update_note/backlinks/tags/daily_note/list_tasks over the vault index, vault-relative path-traversal-safe, atomic writes; client setup in `docs/mcp.md`. Bezel has no MCP pieces (agent = cosmetics, ui::automation = a11y tree). Screenshot-verified (`SHOT_MCP=1`) + JSON-RPC transcript.
- [x] **App CLI** — `mindvault` CLI: search, create, daily, capture, export; scriptable, documented. _(M)_ (headless; no open command by design)
- [x] **Iconic note graph + relations polish** — Obsidian-style graph: node sizing by links, tag/attachment nodes, filters, forces, hover highlight, local graph depth; relations (backlinks/outgoing/unlinked) polished. _(M)_
- [x] **Runtime memory-leak check + optimisation** — long-session RSS profiling, leak hunt (listeners, caches, images), idle footprint budget. _(M)_
- [x] **Rendering optimisation** — frame-time profiling, culling/virtualisation audit, large-note + large-vault smoothness budgets. _(M)_
- [x] **Persistent settings after every change** — audit ALL settings/config: every change writes through immediately and survives restart/crash; no apply-button-only state. _(S-M)_
- [x] **Obsidian-identical default keyboard bindings** — full default hotkey set matches Obsidian's; rebindable on top. _(S-M, with command registry)_ Wave 11 final audit: context/bindings-audit.md — Ctrl+1–9 tabs, Ctrl+Shift+N, Ctrl+K link, Ctrl+/ comment, Ctrl+; property, Ctrl+L checkbox, Ctrl+Shift+K delete line, Ctrl+]/[ indent, Ctrl+E reading unshadowed, mac Cmd+Opt+F replace alias; binding table pinned by test.

---

## Bezel reuse (check Bezel before building from scratch)

Upstream: github.com/crabtalk/bezel · docs bezel.gallery (llms.txt) · MIT.
Vendored 0.3.2 / bezel-gpui =0.4.1 (synced 2026-12-21, upstream 61a31d7;
see context/bezel-sync-notes.md).

- [x] Bezel sync wave: vendored 0.2.35 → upstream 0.3.2 + bezel-gpui =0.4.1
      (Doc::blocks Vec<SharedBlock>, editor History Rc<Doc>); decision: keep
      vendoring (local wikilink/tag/table changes stay local); canvas,
      terminal, agent, facade vendored, browser skipped (Linux-disabled).
      Notes: context/bezel-sync-notes.md
- [x] Command palette on ui::palette::CommandPalette (+ ui::search rows);
      hotkey settings read truth via ui::keys, chords via ui::pending
- [x] Split panes + dockable sidebars on ui::split + ui::docking + ui::drag (Wave 11 layout: drag tabs between panes, edge-drop split/re-axis, responsive sidebar shrink/auto-hide; nested >2 panes explicitly not supported)
- [x] Calendar pane on ui::date::Calendar; date properties use same picker — Wave 11 nav: pane embeds the Bezel picker as jump-to-date (opens daily note), date property edit/add use the same picker via `calendar_view::make_picker` (task dialog unified too); pane grid remains on `ui::date::month_grid` for note dots/week numbers.
- [x] Bases/table view on ui::table; filters via ui::multi_select/combobox (Wave 5)
- [x] Virtualize explorer/search/tags with ui::list; tree via ui::tree (Wave 11 layout: explorer already virtual; search on VariableList, tags/tag-notes on virtual_list, paint caps removed)
- [x] Theme configuration: Brand/Tint sliders + ui::color::ColorPicker +
      set_palette custom colors, persisted global, live preview
- [x] Wikilink hover preview via ui::hover_card; autocomplete via editor
      MentionSource; slash items via editor set_slash_items (Wave 9 hover
      card; autocomplete was already wired)
- [x] Dataview/Tasks/Kanban fences via markdown set_block_renderer (Wave 5)
- [x] Canvas: adopt upstream bezel-canvas (JSON Canvas import/export,
      tools, snap, minimap, mindmap) for Obsidian .canvas parity — Wave 4
      (FREE layout, not mindmap; see Canvas item above)
- [x] Iconize built-in via upstream ui::icon_picker + Icon::named (Wave 5)
- [x] Integrated terminal via upstream bezel-terminal (host PTY) (Wave 5: portable-pty host, tabs, Ctrl+backtick toggle, cwd=vault, open/height persisted per vault)
- [x] Perf phase instrumentation: ui::stats meter (fps/GPU/memory) +
      floating overlay; adopt upstream editor/markdown perf changes
- [x] MCP/CLI visual testing via ui::automation accessibility tree — Wave 14: `SHOT_A11Y=1` shot route writes `<stem>.a11y.json` (controls + problems), `SHOT_A11Y_STRICT=1` gates; MCP server has no window so no fake MCP tool (see `context/a11y-visual-testing.md`). Found+fixed 2 unnamed text inputs (graph filter, outline search); 1 zero-size EmptyTabList remains (strict gate opt-in).
- [x] Web viewer: bezel-browser is macOS/Windows/web only, Linux disabled —
      needs separate decision

---

## Obsidian reference gaps (2026-12-21, from MD's reference screenshots)

Catalogue: ~/workspace/notes/obsidian-reference/INDEX.md (20 shots,
Obsidian 1.15.1, settings-heavy). W11 uses INDEX.md side-by-side.
Verified not duplicates of items above (native menus already in
Appearance settings; pinned tabs ≠ pinned palette commands).

- [x] **Keychain / secrets store** — OS-keychain-backed store for plugin/
      MCP/AI API keys, never plaintext in vault; settings page + plugin
      API access capability-gated. _(M, W6 plugin runtime / W12)_ MVP
      landed Wave 6 with the plugin host: `secrets.rs` over the OS
      keychain (keyring crate), namespaced per plugin+vault, `secrets`
      permission never auto-granted, key-name index only in vault state,
      no plaintext/file fallback. W12 remainder: passphrase-encrypted
      local fallback + unlock UX, global key-name index, rotation/expiry
      prompts, per-secret access confirmation, app/MCP/AI keys on the
      same store (see `context/plugin-api.md` §8).
- [x] **Slow-startup diagnostic + hardware-acceleration toggle** —
      Wave 14 breakdown: fields & entities / theme install / vault
      restore / hooks & update check, in the slow notice + About
      row (`diagnostics::startup_breakdown_line`, tested). No
      HW-accel toggle by design (GPUI GPU + software fallback, no
      switch); About + overlay say so.
- [x] **Custom app icon / native menus / window frame style / settings
      in own window** — Wave 14: custom icon setting
      (Settings → Appearance → Platform; Linux user desktop-entry
      override, macOS/Windows bundle icon honest limit — GPUI has
      no runtime icon API), native menus done (macOS). Wave 15:
      settings in its own window (standing preference + modal
      pop-out; same `NotesApp` entity rendered in a second window,
      `app/src/settings_window.rs`) and window frame style
      (MindVault frame / Native frame, persisted; GPUI takes
      decorations at window creation, so it applies to new
      windows and after a restart, and a compositor without
      server decorations keeps the MindVault frame).
- [x] **Inline title + properties-in-document modes** — Wave 11 (Settings → Editor → Display; click title renames, properties card/source/hidden, status-bar mode toggle). Original: — editable inline
      title toggle; properties visible/source/hidden; editing mode in
      status bar. _(S-M, W8/W11)_
- [x] **Files/links behaviour toggles** — Wave 11 (Files & links tab, per vault). Original: — confirm-before-delete,
      delete-attachments policy (ask/always/never), always-focus-new-tabs,
      default-file-to-open. _(S, W9/W11)_
- [x] **Backlinks footer toggle** — pre-existing in-document section + Settings → Editor row; Wave 11 also gates it on the Backlinks core plugin. Original: — show backlinks at bottom of notes
      (in-document), menu checkmark. _(S, W9/W11)_
- [x] **Canvas behaviour settings** — Wave 11 Canvas tab: default location, snap-to-objects (Bezel `snap_reach`), card names, zoom threshold hiding card content. Mouse-wheel pan / Ctrl+drag switches not offered: the canvas engine has one gesture set, and the tab says so. Original: — default location, mouse-wheel pan,
      Ctrl+drag action, card names, snap grid/objects, zoom threshold
      hiding card content. _(S, W11; zoom threshold perf W6.5)_
- [x] **Pinned palette commands** — pin/manage commands in command
      palette (separate from ribbon pins). _(S, W9/W11)_ — Wave 11:
      Commander palette pins lead the empty-query palette in pin
      order (then alphabetical, reference #22), boosted while
      searching, pin glyph on the row; managed in Settings →
      Hotkeys (reference #14's list, with reorder/remove).
- [x] **Copy path variants** — as app URL, from vault folder, from
      system root; submenu in note/explorer menus. _(S, W11/W12 URI)_
      — Wave 11: `Copy path ▸` submenu (reference #18) in note,
      explorer-note, attachment and folder menus + palette
      commands; app URL spelled `mindvault://open?vault=…&file=…`
      (percent-encoded; the URI handler itself stays W12);
      confirmation notice; unsaved/outside-vault refusals honest.
- [x] **Hotkey conflicts + filter chips** — Wave 11: Conflicts
      (live count) / All / Assigned / Assigned by me / Unassigned
      chips with counts, text filter, conflict rows name the other
      command, Blank + pills, chips/rows keyboard-focusable.
      Original: — conflicts count, All/Assigned/Assigned-by-me/
      Unassigned filters, Blank pills. _(S, W11)_
- [x] **Palette command inventory gaps** (reference #22) — Close tab
      group, Create note to the right, Decrease/Increase font size
      commands, popout-window variants of create commands, namespaced
      command naming audit. _(S, W9/W11; tab groups item exists above)_
      — Wave 11: Close this tab group, Create note to the right
      (unbound; Ctrl+Shift+N = create note in new tab, Obsidian), Close window (Ctrl+Shift+W) added; font-size
      search reaches Zoom in/out (document font size, keyworded);
      formatting commands registered. Remaining honestly: popout
      variants of create commands (new-window exists per note;
      create-in-popout does not) and full namespacing (category
      column instead of `Category: Title`).
- [x] **Quick switcher footer/recents parity** (reference #25) — recents
      on empty query, vault-relative paths, mixed file types, footer
      hints ctrl+Enter new tab / ctrl+alt+Enter right / shift+Enter
      create. _(S, W9)_ Done with the Wave 9 switcher upgrades above.
- [x] **Graph hover-dim + label fade parity** (reference #23/#24) —
      verified + Wave 14: hover emphasis extracted/tested
      (`graph::hover_emphasis`), label fade slider + hub bonus,
      labels now wrap (~110px, ≤3 lines) instead of one long line,
      orphan/attachment/tag/existing toggles in Controls.
      Screenshots `wave14-shots/graph-{before,after}.png`
      (`SHOT_GRAPH_HOVER=1` seeds hub hover).
