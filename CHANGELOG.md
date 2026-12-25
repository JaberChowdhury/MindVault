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

## [0.0.8] - 2026-12-25

### Bug fixes

- **pdf:** table inline math glyphs so row height matches wrap (`c8fdfea`)
- **syntax:** serialize registry install test for plain cargo test (`74fa69f`)

### Chores

- **release:** update.json for v0.0.7 (`a940f92`)
- **release:** v0.0.8 (`d2d2ec0`)
- **release:** v0.0.8 changelog (`b98a93f`)

## [0.0.7] - 2026-12-25

### Features

- **mobile:** isolated Android/iOS port on gpui 0.3 + gpui-mobile (`be48dd6`)
- **mobile:** Obsidian-style UI - vector icons, explorer drawer, icon bottom bar, palette, editor toolbar (`c22cf10`)
- **mobile:** Material 3 / Material You UI via gpui-kit-material-color seed schemes (`562498c`)
- **sync:** vault-sync crate - binary Noise-PSK LAN protocol, live push, chunked delta big files (`02955e1`)
- **sync:** desktop LAN sync settings, pairing, live reload, presence (`44eb310`)
- **sync:** mobile LAN sync settings/pairing/live; bottom bar icons only no background (`35f7243`)
- **mobile,desktop:** Claude-style neutral default theme; modal depth (`3bd8431`)

### Bug fixes

- **svg:** theme-adaptive monochrome paint, PDF vector for inline/embed/wikilink (`6a0eb36`)
- **responsive:** compact breakpoints for low-res/old-aspect laptops (`37029a4`)
- **mobile:** don't package duplicate gpui .so, strip debug APK (`ea4f0f0`)
- **mobile:** release native lib + strip dev debuginfo, APK 831MB->installable (`ed08d3a`)
- **mobile:** package x86_64 native lib for emulator (`486345f`)
- **mobile:** system back navigates in-app, constrain card/text overflow, ascii glyphs (`74852bb`)
- **mobile:** paint svg icons (text_color) and focus root so system back reaches escape handler (`9380ac4`)
- **mobile:** back from Search/Capture/Settings, overlay safe-area, long-press menu on release (`1c6e200`)
- **mobile:** real long-press menu via GPUI gesture, occluded backdrop, themed status bar (`fb78e79`)
- **mermaid:** editor preview fits pane, centered, clipped (`da4b3ac`)
- **i18n,diagnostics:** sync tab strings all locales; serialize last-error tests (`19f343d`)
- **mobile:** settings cards do not shrink/clip in scroll (`a13e5fd`)
- **mobile:** pair over live session, one-shot Done rejected by live server (`b48fe19`)

### Chores

- **release:** update.json for v0.0.6 (`ae01f17`)
- **release:** v0.0.7 (`649fb87`)
- **release:** v0.0.7 changelog (`f5e4ddc`)
- **release:** v0.0.7 changelog with responsive fix (`87516df`)
- **release:** v0.0.7 changelog with mobile port (`dec3e22`)
- **release:** v0.0.7 changelog final (`a800c65`)
- **release:** v0.0.7 changelog final (`4686430`)
- **release:** v0.0.7 changelog with i18n fix (`42b2f90`)

## [0.0.6] - 2026-12-24

### Bug fixes

- **todo:** glass board/modal, full-card drag ghost, big description, SVG support, Windows GUI subsystem (`23098c9`)
- **svg:** generic font families resolve, live inline svg diagram widget (`cae6cf2`)

### Chores

- **release:** v0.0.6 (`52f090c`)

## [0.0.5] - 2026-12-24

### Bug fixes

- **release:** v0.0.4 manifest notes from changelog (`6754661`)
- **release:** changelog previous-tag excludes annotated release tag (`b32a607`)
- **appearance:** icons no longer scale with Ctrl +/- zoom (`35a1d20`)
- **editor:** default editing mode applies to new tabs and leaving reading (`233bab4`)
- Obsidian line height, live default mode, .todo always a board (`07068a4`)

### Chores

- **release:** update.json for v0.0.4 (`6377842`)
- **release:** update.json for v0.0.4 (`b238ab9`)
- **release:** v0.0.5 (`129a098`)

## [0.0.4] - 2026-12-24

### Features

- **editor:** LivePreview mode on the source text buffer (`5ac8b71`)
- **app:** four view modes — block editor, live preview, source, reading (`3def080`)
- **properties:** user-friendly redesign — picker, library, typed chips (`2dcbb97`)
- **theme:** G2 corner curves by default, G0-G3 in Appearance (`66e370a`)
- **mermaid:** ZenUML rendering + readable full-height diagram sizing (`78c1f85`)
- **update:** Settings Updates tab, rendered changelog, static manifest feed (`7352868`)
- **markdown:** live preview paint — decorated source with Shown caret mapping (`4e7730b`)
- **history:** timeline commits, full-width added-file diff, rendered preview, Bengali wrap (`e285a4c`)
- **plugins:** ribbon options are built-in plugins with own settings pages (`1c16269`)
- **appearance:** icon size setting, icons scale with Ctrl +/- zoom (`a5c8462`)
- **settings:** Apple HIG grouped-card redesign (part A) (`68a411d`)
- **settings:** Apple HIG grouped-card redesign (part B) (`b6c5b54`)
- **editor:** live preview formatting + text-buffer offset grouping (`c2f019b`)
- **editor:** live preview widgets — diagram fences, pictures, embeds (`2f9daf6`)
- **editor:** Obsidian spacing tokens, heading scale, readable defaults (`72b23b3`)
- **editor:** live preview table grid, spellcheck, line numbers, decoration cache (`d73a9ba`)
- **markdown:** live preview decoration completeness (`84c4dd9`)
- **nav:** Obsidian breadcrumb bar with per-pane history (`c73c724`)
- **sidebar:** animate left/right sidebar toggle slide (`96cf9a2`)
- **editor:** Obsidian spacing tokens, heading scale, readable defaults (`03ad7d3`)
- **editor:** live preview spacing rhythm and full-width widgets (`4ac4b27`)
- **dev:** developer mode overlay bottom-right with sparklines (`5ec2611`)
- **todo:** .todo board files - format, CLI, board UI, modal (`a24cefc`)
- **zoom:** 25-500% document zoom, mermaid box scales with it (`6948d4e`)
- **editor:** left alignment default, line numbers off by default (`176701f`)
- **editor:** left + full width default, readable column opt-in (`9f543be`)
- **mcp:** full app control — 55 tools, tiers, token, resources/prompts, live log modal (`fdf9daa`)

### Bug fixes

- **update:** compact floating prompt, ask before restarting (`29ca053`)
- **explorer:** move Tree/Navigator switch to Settings only (`40e23c7`)
- **properties:** clippy wildcard arms (`fc17912`)
- **source:** uniform mono gutter, current-line highlight, fold markers (`4b4809e`)
- **outline:** animated scroll to heading with highlight flash (`1bc8546`)
- **slides:** Exit presentation chip, occlude overlay so clicks cannot close app (`d511372`)
- **properties:** literal escapes, library row crowding, chip stretch (`f367467`)
- **properties:** drop library type chip so names fit (`41d9bfc`)
- **editor:** setext underline typed under a paragraph makes a heading (`8847202`)
- **markdown:** ordered marker column scales with font and digits (`4d9bf63`)
- **overlays:** occlude every scrim overlay so clicks cannot fall through to caption/app (`09d83e5`)
- **source:** left-edge full-width layout like a code editor (`c6b3bc5`)
- **focus:** no top pad — line 1 starts at the top, clean SHOT_SOURCE seed (`b3e6584`)
- **mermaid:** expanded viewer reuses fence renderer, supersampled raster, background toggle (`c51dd75`)
- **update:** single status-bar pill for the whole update flow (`677ff8f`)
- **file-ops:** in-app rename, create in folder, in-app save, title=file name (`a3d5d53`)
- **sidebar:** target_open is test-only (`714e191`)
- **sidebar:** titlebar switcher waits for animated width (`a5380ff`)
- **sidebar:** drop titlebar strip clip that cut the toggle (`4dfa87d`)
- **graph:** Obsidian parity - all nodes, spread layout, small muted dots, zoom label fade, floating chrome (`8f03799`)
- **statusbar:** remove duplicate help button, keep ribbon help (`9c760a0`)
- **integration:** ordered marker test for em spacing tokens (`d19257c`)
- **editor:** repair live preview union compile errors (`5fe593c`)
- **integration:** mermaid prepare on usvg 0.51 resolver API (`3720cb6`)
- **bundle:** strip via linker flags (config strip= is ignored, kept 2.9MiB symtab) (`f27e8b1`)
- **integration:** live preview fence doc_scale for zoom (`d087112`)
- **integration:** icons scale to 500% zoom, drop dead viewer cache (`0677278`)
- **todo:** render column titles in board header (`554a607`)
- **integration:** close icon size setting row (`dfd1e33`)
- **integration:** icon tokens, group headers, HashSet, rename API (`790ae34`)
- **integration:** clippy gate warnings (`30585f1`)
- **integration:** restore needed todo id clones, allow test eprintln (`2f5cc95`)
- **integration:** redundant clone in todo test (`c7f070c`)
- **integration:** i18n update prompt wording (`5153da0`)
- **integration:** mermaid cache test est_bytes arg (`6f99575`)
- **todo:** full-width board, neutral cards with accent stripe, G2 chips, Bezel color picker (`3c0b499`)
- **integration:** icons test usvg 0.51 Option bounding box (`59177fd`)
- **integration:** handle indent test follows 1.5em spacing token (`8677956`)
- **integration:** ordered marker test follows em base column (`11a5d9b`)
- **integration:** source_lines tests opt into line numbers (`a8af198`)
- **integration:** gutter tests follow two-digit minimum and default-off (`58e3308`)
- **todo:** cards on Settings surface_card, monochrome chips, no glow (`074dd29`)
- **integration:** gutter growth test uses visible line (`f117159`)
- **integration:** theme radius tests follow G2 default (`10c1610`)
- **integration:** syntax registry test parallel race (`7f459b4`)
- **integration:** MCP update_check uses feed_for/check_feed (`d7abfd7`)

### Performance

- **fps:** 120Hz pacing — hover/drag leases, graph timers, terminal poll; frame p50/p95/p99 in stats (`c58d570`)
- **search:** intern BM25 terms, dedupe rel paths (Wave 16 memory) (`5527690`)
- **caches:** byte budgets for raster/transclusion caches (Wave 16 memory) (`ed8f4d2`)
- **memory:** shared Arc<str> note bodies, interned semantic vectors (Wave 16) (`6795c8a`)
- **editor:** weight-cap undo snapshots by retained blocks (Wave 16 memory) (`098b919`)
- **graph,explorer:** cache colour groups + explorer paint sets; no per-frame HashSets (`57ece7d`)
- **editor:** fuse hidden-mask into gaps pass (one less O(blocks) alloc/frame) (`2a05204`)
- **graph:** reuse sim scratch (quadtree/stack/collision grid) across ticks (`277f5fc`)

### Documentation

- **showcase:** commit MD 1460-line renderer showcase (was uncommitted, kept getting lost) (`710d1d7`)
- **editor:** live preview feature matrix (`15a1a72`)
- **memory:** Wave 16 audit table + rustfmt (worker B) (`cd7fe1f`)
- **bundle:** wave16 research + measured sizes (GUI -9.1%, total -9.3% Linux) (`cadbb0a`)
- **wave16:** FPS audit, bottlenecks, before/after frame numbers (`58c93ea`)
- **perf:** wave16 baseline + Zed bundle research (`f034516`)
- **perf:** wave16 results bundle -9.3% memory caps fps 120Hz (`41f13c6`)
- **integration:** footprint v0.0.4 numbers, flatpak metainfo screenshots/releases (`b5780d8`)

### Tests

- **markdown:** showcase renderer regression (parse/headings/mermaid/round-trip) (`03f6613`)
- **graph:** ignored per-tick step bench (233/500/2000 nodes) (`6a2206d`)

### Build & packaging

- **release:** Zed-style bundle-config (opt-z shell, opt-3 deps/hot, ICF, macOS unexported) (`6df9274`)

### Chores

- **deps:** accept Dependabot PRs #2-#7 for v0.0.4 (`948c853`)

### Style

- rustfmt wave16-fps files (`4242aa4`)

### Other changes

- Plugin order: drag reorder ribbon and settings, off disappears in place (`7f51c94`)
- Live preview interactions: checkbox/link clicks, exact selection mapping, line folding, outline jumps (`1dcb2e8`)
- release: v0.0.4 version, changelog, README, update manifest seed (`5f4a016`)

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
