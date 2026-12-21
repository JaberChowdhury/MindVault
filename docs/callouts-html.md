# Callouts, comments, highlight and raw HTML

MindVault reads the Obsidian spellings below in the editor, in preview
and on save. Everything round-trips: what is written is what the next
parse reads, and unknown constructs are preserved rather than dropped.

## Callouts

```markdown
> [!note] A titled note
> Body text.

> [!faq]- Folded question
> Hidden until the chevron is pressed.

> [!warning]+ Foldable, starts open
> Body.

> [!recipe] A custom type
> Unknown types keep their label and paint as callouts.
```

- `[!type]` starts a callout; the rest of the line is its title.
- `-` after the marker makes it foldable and starts it collapsed;
  `+` makes it foldable and starts it expanded. Folding in the editor
  is view state — it never rewrites the file.
- Known types (with Obsidian's icons and colours): `note`, `abstract`
  (`summary`, `tldr`), `info`, `todo`, `tip` (`hint`, `important`),
  `success` (`check`, `done`), `question` (`help`, `faq`), `warning`
  (`caution`, `attention`), `failure` (`fail`, `missing`), `danger`
  (`error`), `bug`, `example`, `quote` (`cite`). The five GitHub kinds
  keep their uppercase `[!NOTE]` spelling when they have no title or
  fold.
- The slash menu's Quote group inserts the common types; typing a
  marker line inside a quote promotes it, custom types included.

## Comments

`%% hidden %%` inline, or a block between `%%` lines, is hidden while
reading and shown dimmed while the caret is in its block. The content
is literal — markdown inside a comment is not parsed — and it is
preserved on save and omitted from HTML export.

## Highlight

`==highlighted==` paints with a yellow wash and toggles with the
editor's highlight chord. `<mark>highlighted</mark>` reads as the same
mark and writes back as `==…==`.

## Raw HTML

A safe subset renders; everything else is preserved verbatim and
painted inert. Nothing is ever executed or fetched, and event
handlers, `javascript:` URLs and similar are refused.

Rendered inline: `<b> <strong> <i> <em> <u> <ins> <s> <del> <sub>
<sup> <kbd> <code> <mark> <br>`, `<a href>` with a safe URL, and
`<img src alt>` with a safe source. Unknown inline tags (a styled
`<span>`, a custom element) keep their text visible and their tags
preserved for the round trip; HTML comments are preserved and hidden.

Rendered as blocks: `<details><summary>…</summary>…</details>` (folds
like a callout; `open` starts expanded), containers such as `<div>`,
`<section>`, `<figure>` and `<blockquote>` around markdown, and
headings/paragraphs/lists written as HTML. A `<script>`, `<iframe>`,
`<style>` or unknown element shows a placeholder naming it, keeps its
exact source, and contributes nothing to HTML export.

HTML blocks are atomic in the block editor; edit their source in
source mode.
