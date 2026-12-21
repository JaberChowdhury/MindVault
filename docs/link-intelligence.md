# Link intelligence (Wave 9)

Page preview, backlinks in document, outline upgrades and inline
tags — Obsidian's core-plugin behaviour, in MindVault's terms.

## Page preview

Hovering a wikilink previews what it names: the whole note, the
heading section (`[[Note#Heading]]`) or the anchored block
(`[[Note#^id]]`), rendered (not excerpted) in a scrollable hover
card. The header opens the note at the fragment. A missing note,
missing heading/block, attachment or drawing says so in the card
instead of painting an empty box.

The card is **read-only** and says so in its footer. Obsidian lets
you edit inside the popover; MindVault does not, because a second
editor entity on a note that may already be open would fight the
first over the same buffer. Clicking the title opens the note,
which is where editing happens.

Settings → Editor → Links:

- **Page preview** — on/off (on by default, as Obsidian's core
  plugin).
- **Require Ctrl for page preview** — Obsidian's option; Cmd
  counts on macOS. The modifier is read when the card would open,
  so pressing it after the pointer is already resting needs a
  slight pointer move to register.
- **Page preview delay** — 0.5s / 1.0s / 1.5s. The floor is
  gpui's own fixed text-tooltip wait, which offers no knob;
  longer choices hold the built card back
  (`ui::hover_card::attach_text_delayed`, fed by
  `markdown::Links::hover_delay`).

A preview paints at most 120 blocks and says when it cut a longer
note; the section extraction is the embed transclusion's own
(cached, heading/block aware).

## Backlinks in document

Settings → Editor → Links → **Backlinks in document** (off by
default, as in Obsidian; also the editor menu item and the
"Toggle backlinks in document" command) embeds a section at the
end of every note, inside the page's scroll: linked mentions
(every line that wikilinks here, grouped by note, with line
context) and unlinked mentions (plain-text title/alias mentions,
each with a one-click **Link**). The section and each half
collapse from their headers; the collapsed header still carries
the counts. Source mode does not show the section.

The Backlinks pane paints the same rows (never collapsed), so the
two surfaces cannot disagree. Rows cap at 100 per half for paint;
headers carry true counts.

## Outline

The Outline pane now has:

- **Search** — case-insensitive substring filter over heading
  text, with an "n of m headings" count. Filtering wins over
  folding: a search never hides its own hits behind a fold.
- **Fold in outline** — chevrons on headings with deeper headings
  under them, plus collapse/expand-all. View state only; the
  document's own heading folds are untouched, and another note's
  outline starts unfolded.
- **Current-heading highlight** — the heading the caret sits
  under, or, once scrolled, the last heading at/above the top of
  the visible page. Clicking a row still jumps (caret + scroll).

## Inline tags

`#tag` in text is recognised by one scanner
(`crates/markdown/src/tags.rs`) shared by live-preview paint,
source-mode colour and the vault index, so what paints is what is
indexed: accent-coloured, clickable (opens the Tags pane filtered
to the tag, descendants included), with a hover card counting the
notes that carry it. Nested `#a/b` tags work; `# Heading`,
`##x`, `#123`, `a#b` and URL fragments are not tags; tags inside
links, inline code and comments do not paint.

Typing `#` opens tag completion from the vault's tags (Wave 3,
verified): picking a row writes the plain `#tag` text. The Tags
pane (tree, counts, click-to-filter) already existed.

One index change came with the shared scanner: `#-foo` and
`#/foo` are no longer counted as tags (the old line scanner
trimmed the punctuation and counted `foo`); Obsidian does not
read them as tags either.
