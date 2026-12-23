# Live Preview editor — feature matrix

Four editor faces, user chooses per tab and per-vault default
(Settings → Editor → Default editing mode; ⋮ View submenu; status chip
cycles; Ctrl+E reading ↔ last editing face; Ctrl+Shift+E source
round-trips to the face it came from):

- **Block** — flat-block editor, each block rendered separately.
- **Live Preview** — Obsidian-like: one text buffer (shared with
  Source), syntax hidden except the caret/selection lines reveal raw
  source. Byte-preserving: switching faces never rewrites the file.
- **Source** — raw markdown, left-aligned like a code editor, gutter.
- **Reading** — rendered, read-only.

## Matrix

| Feature | Block | Live Preview | Source | Reading |
|---|---|---|---|---|
| Headings (ATX + setext) | rendered | sized, marks hidden, caret reveals | raw | rendered |
| Bold/italic/highlight/strike/code, multi-line | rendered | styled, delimiters hidden incl. across lines | raw | rendered |
| Links / wikilinks / aliases | click navigates | label shown, click navigates, hover preview | raw | click navigates |
| Images (local/remote, `\|width`) | inline | inline widget + caption, click reveals line | raw | inline |
| Embeds `![[note#heading#^block]]`, PDF, drawing | transcluded | transcluded widget, caret reveals | raw | transcluded |
| Mermaid fences (incl. ZenUML) | diagram widget | diagram widget full-width/full-height, caret in fence reveals source | raw | diagram |
| Chart / tasks / dataview fences | widget | same widget element | raw | widget |
| Tables | grid, editable cells | grid (align/zebra/formatting in cells), caret row raw, Tab cell→cell, Tab in last cell appends row | raw | grid |
| Task checkboxes | click toggles | click toggles, undoable | type `[x]` | click toggles |
| Callouts | styled, foldable | styled, per-type colour, `[!x]-` folded body hidden until caret inside | raw | styled |
| Math inline/block | typeset | typeset atom / display line, caret reveals | raw | typeset |
| Footnotes | superscript + defs | superscript + muted defs, click jumps | raw | superscript |
| Tags | chips, click searches | chip wash, click searches | raw | chips |
| Comments `%%…%%` | hidden | hidden until caret | raw | hidden |
| Frontmatter | properties card | properties card, caret reveals YAML | raw | properties card |
| Inline HTML (safe subset) | rendered | tags hidden, safe subset styled, script/style inert | raw | rendered |
| Code fences | syntax highlight, copy | syntax highlight (tree-sitter), language label, copy affordance | raw | highlight |
| Indented code | mono band | mono band | raw | mono band |
| Spellcheck | squiggles + suggestions | squiggles + suggestions (prose only) | off | n/a |
| Find/replace highlight | yes | yes | yes | find only |
| Vim mode | yes | yes (text buffer) | yes | no |
| IME / multi-cursor | yes | inherited from text buffer | yes | no |
| Folding | headings/fences | heading/fence fold markers in gutter | yes | n/a |
| Line numbers | setting | setting (source gutter) | setting | no |
| Readable line length | centred column | centred column | full width left | centred |
| Zoom / font size | scales | scales (em spacing tokens, heading scale h1–h6) | scales | scales |
| Obsidian spacing rhythm | tokens | tokens (heading/block/list gaps) | line-height only | tokens |
| Outline click | animated scroll + flash | animated scroll + flash | animated | animated |
| Word count / status | yes | yes | yes | yes |

## Performance

- Decoration cache keyed by line content + context + line-info +
  reveal (bounded); frame tables (analysis, table groups, widget
  plan) cached by document generation + typography + gutter +
  revealed lines, so scrolling/blinking redecorates nothing and a
  keystroke redecorates only changed lines.
- Column virtualisation: only visible + half-screen lines build.
- Mermaid drawn/raster caches keyed by content hash; measured widget
  heights keyed by body hash — scrolling the 1460-line showcase
  (38 diagrams) does not re-render diagrams.
- Debug-build decoration numbers on the showcase: contexts ~0.2 ms,
  decorate-all ~0.7 ms, 60 visible lines ~0.03 ms cached.

## Known gaps (honest)

- Plugin-claimed fence languages are not widgets in LP: the fence
  registry answers only by painting (needs a window), but collapsing
  body lines must be decided before building them. Needs a registry
  `claims(language)` API. Built-in chart/tasks/dataview/mermaid work.
- Bases/kanban have no fence form in the block renderer (`.base`
  files / board view), so there is nothing to embed; excalidraw works
  via `![[drawing.excalidraw]]`.
- Inline image/embed among words stays an alt-atom/link (block
  parity: only sole constructs transclude). Sole construct inside a
  quote/callout is not a widget yet (list marker is).
- Block math is the linear typeset form, not stacked-fraction display
  painting, and is not centred. Multi-line inline math is not
  typeset. Multi-line HTML formatting tags hide but don't style
  across lines. `<details>` body is not folded in LP.
- Callout fold chevron honours the source `[!x]-` marker; toggling
  fold state from the chevron needs LP fold-state plumbing
  (block-index-keyed folds don't map to line indices).
- Tables inside quotes/lists are not recognised (shared context
  limit). Enter in a table cell inserts a newline (Tab navigates).
- Very wide mermaid diagrams shrink to fit width at full height
  (Expand for detail) rather than the block box's readable-floor pan.
- Escape inside a widget control (`LeaveBlock`) is not wired in LP;
  click out / arrow keys work.
