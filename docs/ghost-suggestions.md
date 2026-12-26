# Ghost suggestions

English ghost-text auto-suggestions while writing prose, in the
LSP style: a faint completion appears after the caret, **Tab**
accepts it, and any other key ignores it. There is never a popup
and Enter is never stolen — Enter refuses the ghost and splits
the block exactly as it always did.

It is the built-in plugin `suggestions` (Settings → Core plugins
→ Ghost suggestions), on by default. Turning it off drops the
vault index and the editor provider returns immediately: no
ghost, no indexing, no cost.

## Sources, ranked

1. **Vault vocabulary** — words this vault itself uses, by
   frequency, plus note titles, headings and `#tags` as phrases
   (`project` → `project alpha`; `#proj` → `#project/active`).
2. **English dictionary** — an embedded ~25k frequency list
   (110 KB front-coded; provenance in
   `crates/feat-suggest/data/README.md`), ranked by frequency.
3. **Titles, headings, tags** below the dictionary.

Two more behaviours ride on top:

- **Next-word prediction**: after a space, a local bigram/
  trigram model trained on the vault's own prose predicts the
  next word, and boosts partial-word candidates it expects.
- **Spell correction**: a word that completes to nothing and is
  one edit (Damerau) from a common word gets a correction ghost
  — `seperate` shows ` → separate`; Tab replaces the word.

Each source has its own toggle on the plugin page, plus minimum
typed characters (default 3) and ghost opacity (default 45% of
the theme's muted text token, so it reads fainter than prose in
every theme).

## Where it never appears

Code blocks and inline code, URLs and link destinations,
wikilinks, inline and display math, frontmatter, HTML tags,
`%%comments%%`, paths/addresses (`example.com/…`, `user@…`),
mid-word carets, selections, multi-caret, IME composition, vim
normal/visual mode, and while any editor menu is open. A
fully-typed known word does not sprout dictionary completions
(`the` does not become `they`); the vault's own phrases still
complete.

## Learning

Refusing a suggestion — typing past it, Enter, Esc, Backspace —
downranks it for that typed prefix in this vault; three
refusals suppress it for that prefix. Acceptances nudge it up.
The record is `.mindvault/suggest.json`; Settings → Core
plugins → Ghost suggestions can reset it. Typing the ghost's
own next character is not a refusal.

## Implementation

`crates/feat-suggest` is pure logic (arena-trie prefix lookup,
context suppression, n-grams, spell correction, learning) with
a <0.1 ms lookup budget pinned by a bench test. The editor
(`crates/editor/src/editor/ghost.rs`) holds a generic host
provider: it asks on caret/document change, paints the ghost in
`Theme::ghost_text(opacity)`, accepts on Tab before indent
(after the wikilink/tag menus that also claim Tab), and reports
refusals. `app/src/suggest.rs` owns the shared state, the index
lifecycle (rebuilds throttled to once per 8 s while typing) and
the settings section.

Known limits: English only; the ghost paints at the caret's
row from the previous frame's layout, so it can lag one frame
behind a just-moved caret; in a list, Tab accepts a visible
ghost instead of indenting (Esc or a space first if you meant
indent); indented code blocks in source mode are not detected
as code.
