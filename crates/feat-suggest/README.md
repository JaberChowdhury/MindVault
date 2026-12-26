# feat-suggest

Ghost-text auto-suggestions for MindVault prose, LSP-style: a faint
completion after the caret, Tab accepts, any other key ignores it.
There is never a popup and Enter is never stolen.

Pure logic only — no gpui or editor types. The app supplies the
caret context (`Context`), the vault's notes (`Engine::index_notes`)
and the settings (`Config`); the editor paints `Suggestion::ghost`
and applies `Suggestion::insert` on Tab.

Sources, ranked: vault vocabulary (words the vault itself uses,
by frequency) above the embedded ~25k frequency dictionary
(`data/README.md`), above note titles, headings and tags. A local
bigram/trigram model trained on the vault predicts the next word
after a space and boosts partial-word candidates it expects. A
word that completes to nothing and is one edit from a common word
gets a spell-correction ghost (`seperate` → `separate`).

Suggestions are suppressed in code blocks and inline code, URLs and
link destinations, wikilinks, math, frontmatter, HTML tags and
comments, and below a minimum typed length (3 by default).
Rejections are learned per vault (`.mindvault/suggest.json`) and
downrank the refused suggestion.

Lookup is a best-first walk over an arena trie; see the
`bench_lookup` test for the <0.1 ms budget.
