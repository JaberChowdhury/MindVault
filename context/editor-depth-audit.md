# Editor-depth audit (Track 5, 2026-12-26, base main 80b6064)

Status key: **works** / **partial** / **missing**. Evidence is file-level;
line numbers drift, module + symbol names are the anchors.

## 1. Multi-cursor — partial (much already exists)

| Capability | Status | Evidence |
|---|---|---|
| Alt+click add caret, Alt+drag range, Alt+Shift+drag column | works | `crates/editor/src/editor/multi.rs` (`alt_pressed`, `extra_drag_to`, `column_carets`), wired in `editor/pointer.rs` |
| Ctrl+Alt+Up/Down (Cmd+Alt macOS) add caret above/below | works | `AddCaretAbove/Below` in `editor/keys.rs`, `add_caret_vertical` in `multi.rs` (block + source-line arms) |
| Type / Backspace / Delete at all carets, one undo step | works | `insert_multi`/`delete_multi` via `markdown::Doc::replace_all`; tests `interaction.rs::multi_caret_*`, `live_preview.rs::multi_cursor_and_vim_work_in_live_preview` |
| Esc collapses to primary | works | `editor/typing.rs::dismiss` clears `extra` first |
| Ctrl/Cmd+D select next occurrence | **missing** | No action/binding; non-mac `ctrl-d` unbound in editor, macOS `ctrl-d` is emacs Delete (`keys.rs`), `cmd-d` free in editor context |
| Arrow/Home/End/word motion moves all carets | **missing** | Every motion funnels through `editor/caret.rs::head_to`, which calls `clear_extra()` — first arrow collapses to primary |
| Enter / paste / formatting at all carets | missing (deliberate) | `multi.rs` module doc: anything but type/backspace/delete collapses rather than guessing. Paste of plain text is the one daily-use case worth adding |
| Copy/cut with several selections | partial | `editor/clipboard.rs::copy` copies only the primary selection; secondaries silently ignored |
| Block / LivePreview / Source | works | Same `Editor` entity; source arm in `add_caret_vertical`/`column_carets`; Reading is read-only by design |

## 2. PDF viewer / annotation — viewer works, annotation missing

`app/src/pdf_viewer.rs` (902 lines): hayro rasterization, prev/next +
jump-to-page, zoom fit-width/50–300%, thumbnail rail (≤24), in-PDF
search over the lopdf text layer, text-layer toggle, copy-page-text,
`#page=N` fragments, embed previews. Honest limits already documented
in its module doc: no glyph positions from hayro, so no search-hit
highlighting on the raster and no drag text selection.

Annotation: **missing** — no highlight, comment, or sidecar anywhere
(`grep -i annotat app/src/pdf_viewer.rs` is empty). Because there are
no glyph positions, text-anchored highlights are not feasible; a
rectangle-region highlight + comment, stored in a sidecar JSON beside
the PDF and painted as an overlay in page-relative coordinates, is.

## 3. Drag/drop + clipboard matrix

| Path | Status | Evidence |
|---|---|---|
| Image paste (clipboard bytes) | works | `clipboard.rs::paste` → `image.rs::paste_image` via host `ImageStore` |
| File-manager copy paste (paths) | partial | `image.rs::paste_paths`: pictures only; a copied PDF/doc falls through to path *text*; in Source mode returns `false` (path text pastes) |
| External file drop into editor | partial | `render.rs` `on_drop<ExternalPaths>` → `image.rs::drop_paths`: pictures become image blocks; **non-image files silently dropped**; **Source mode silently drops everything** |
| Explorer file drag into editor | works | `editor::FileDrop` + `app/src/explorer_drag.rs` (`[[wikilink]]` / embed / link by type); folder drag inserts nothing |
| External file drop onto explorer | **missing** | No `ExternalPaths` handler anywhere in `app/src` |
| Drag note tab (reorder / between panes / to edge) | works | `app/src/tab_state.rs`, `app/paint.rs` docking drops, tab ghost |
| Drag explorer item (move/rename) | works | `app/paint.rs` `on_drop<FileDrop>` on folders/root |
| HTML paste in | partial | `clipboard.rs::paste_markdown`: HTML fragment arriving as text converts via `markdown::paste_html`; gpui clipboard has no HTML flavour, so a browser copy's rich flavour never arrives (documented in code) |
| HTML copy out | partial (platform limit) | Copy puts markdown source (`selected_source`); `app/export_pane.rs` "Copy as HTML" copies markup as plain text and says so — gpui `ClipboardItem` has string/image/paths only, no HTML flavour |
| Paste-plain (Ctrl+Shift+V), URL paste linking selection, TSV→table | works | `clipboard.rs` |
| Copy from Reading view | partial | Reading is a rendered surface; selection copy is the editor's. (Not in this track's slice list; noted.) |

## 4. Accessibility — partial (Wave 11 base, editor surface is the hole)

| Capability | Status | Evidence |
|---|---|---|
| AccessKit tree exists | works | gpui `role`/`aria_label`/`aria_selected`/`aria_toggled`/`on_a11y_action`; `crates/ui/src/automation.rs` reads the tree; `crates/ui/tests/automation.rs` |
| Buttons/menus/tabs/switches labelled | works mostly | `crates/ui/src/widgets/buttons.rs` (label = name; icon buttons require caller label), `menu.rs` Menu/MenuItem+label, `tabs.rs` Tab+label+selected, `app/src/shell.rs::icon` derives name from key slug |
| Text fields labelled + value + SetValue | works | `crates/ui/src/input/element.rs`: TextInput/MultilineTextInput/PasswordInput, `aria_label`, `aria_value`, placeholder |
| Keyboard traversal + visible focus | works | `crates/ui/src/focus.rs`: Tab/Shift-Tab global, `focusable`/`pressable` paint `theme.ring` border on `:focus-visible`, Enter/Space activate; app routes chrome through `tab_press` (`app/commands_pane.rs`) |
| **Editor surface itself** | **missing** | Zero `role`/`aria_*` in `crates/editor/src` — the main text surface is anonymous in the tree; a screen reader gets no "note editor", no value |
| Explorer tree rows | partial | `crates/ui/src/tree.rs::tree_row` has no role/label (label text is a child, so name may be inferred by some readers, but no TreeItem/selected/expanded state); keyboard cursor exists (`cursor` param) |
| PDF viewer controls | partial | Text-labelled buttons in `pdf_viewer.rs::render`; icon-only controls rely on tooltip text, not all carry `aria_label` |
| Honest limits | — | gpui/AccessKit has no live-region/announcement API in use, no caret/selection exposure for a custom-painted editor (AccessKit text runs would need the editor to publish per-block text nodes — a project, not a slice); focus ring is border-colour only |

## 5. IME composition — works, one multi-cursor interaction bug

`crates/editor/src/editor/input.rs` implements full `EntityInputHandler`:
`text_for_range`/`selected_text_range`/`marked_text_range` (UTF-16
conversion via `ui::input`), `replace_and_mark_text_in_range` (preedit,
composition selection, replaces selection on Linux-style no-range
arrival), `unmark_text` commits as one undo step with history+autosave
publication, `bounds_for_range` anchors the candidate window (RTL-aware),
`character_index_for_point`. Vim non-insert modes refuse composition.
Tests: `interaction.rs::a_composition_replaces_the_selection_and_unmark_commits_it`,
`undo_after_an_ime_commit_skips_the_half_composed_text`,
`live_preview.rs::ime_composition_in_live_preview_is_one_undo_step`,
`crates/ui/tests/ime.rs` for `TextField`.

Gap: composition does not clear secondary carets. `begin_composition`
leaves `extra` in place while the primary selection is rewritten by
preedit, so a later commit/typing can apply `insert_multi` at stale
secondary offsets. Fix: collapse secondaries when composition begins
(same rule as every non-multi edit).

## Slice plan (daily-use priority)

1. Multi-cursor completion: Ctrl/Cmd+D next occurrence; arrows/Home/End/
   word motion (plain + shift-extend) move/extend **all** carets.
2. Clipboard/drag gaps: multi-selection copy/cut + plain-text paste at
   all carets; external drop/paste of non-image files inserts a link
   (embed for paintable types) instead of silence; Source-mode external
   drop inserts markdown text; external drop onto explorer copies into
   the vault.
3. IME: collapse secondaries on composition start (+ test).
4. Accessibility: editor surface role+label; tree rows TreeItem role +
   selected/expanded; PDF viewer icon controls labelled.
5. PDF annotation: rectangle highlight + comment, sidecar JSON,
   overlay + list + delete in the viewer.

## Outcome (2026-12-26, branch `muse/editor-depth`)

All five slices landed as separate commits after this audit:

1. Multi-cursor: Ctrl/Cmd+D (`SelectNextOccurrence`; first press selects
   the word, then each next whole-word occurrence, wrapping), arrows /
   Home / End / word motion plain+shift move or extend every caret,
   secondary selection wash made translucent (it paints over glyphs).
   Found and fixed a latent `Doc::replace_all` bug: landed carets were
   not adjusted for earlier same-block replacements, so the second
   keystroke of a Ctrl+D edit landed in the wrong word.
2. Clipboard/drag: copy/cut join all selections (document order,
   newline-joined; cut is one undo step), single-line plain paste
   lands at every caret; dropped/pasted non-image files copy into
   attachments and insert an embed/link (wikilink setting honoured);
   Source-mode drop inserts markdown; external files dropped on the
   explorer copy into that folder (folders reported, not recursed —
   the import wizard owns trees). HTML flavour copy/paste stays a
   platform limit (gpui clipboard has no HTML flavour).
3. IME: composition start collapses secondary carets.
4. Accessibility: editor surface `MultilineTextInput` role + per-mode
   label; explorer rows TreeItem + label/level/selected/expanded; PDF
   viewer fields/controls labelled. Document text is still not
   published as AccessKit text runs — that remains a project.
5. PDF annotation: Annotate mode drags a region highlight on the page,
   comment in the rail, persisted to `<file>.pdf.annotations.json`
   beside the PDF (atomic write; empty list removes the sidecar;
   malformed sidecar reported, not emptied). Region-anchored, not
   text-anchored: the viewer has no glyph positions.
