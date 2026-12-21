# Search

MindVault's vault search (Ctrl+Shift+F, the ribbon magnifier, or the
"Search in vault" command) is ranked full-text search over every note —
opened or not — plus the extracted text of PDFs in the vault. The same
engine backs `mindvault search` on the CLI and the MCP `search_notes`
tool.

## Ranking

Results are ranked with BM25 over field-weighted tokens: title counts
most, then aliases/tags, headings, path, and body text. A search term
also matches tokens it prefixes (`rel` finds "release", at reduced
weight), and a term that only matches the title as a fuzzy subsequence
(`rlspln` → "Release plan") still finds the note, ranked last. Exact
title/phrase hits get a boost on top of BM25, so the best match is
first and Enter opens it. ↑/↓ move through results; the panel header
toggles snippet context and title-vs-relevance sort (both persisted,
also in Settings → General).

The index is maintained incrementally: saves and external (watcher)
changes re-tokenise only the notes that changed, and token statistics
plus extracted PDF text persist in `.mindvault/search-index.json`, so
restarting does not re-tokenise the vault. Deleting that file is safe;
it is a cache.

## Query syntax (Obsidian operators)

| Syntax | Meaning |
|---|---|
| `release plan` | both terms (implicit AND), substring match |
| `"exact phrase"` | exact phrase |
| `-term`, `-"phrase"`, `-(a b)` | exclude |
| `a OR b`, `(a b) OR c` | alternation / grouping |
| `path:Projects` | vault-relative path contains |
| `file:plan` | file name contains |
| `content:tomatoes` | body contains |
| `tag:project`, `tag:#project/cli` | tag, nested tags included |
| `line:(ship cli)` | terms together on one line |
| `section:(gardening tomatoes)` | terms together in one heading section |
| `task:write`, `task-todo:write`, `task-done:tag` | terms in a task line (any / open / done); empty `task-todo:` lists notes with open tasks |
| `/rel[a-z]+se/`, `/RELEASE/i` | regex (case-sensitive unless `i`; also `m`, `s`, `x`) |
| `[status:progress]`, `[status]`, `[status:]` | property value contains / exists / present-but-empty |

Invalid queries (unclosed quote, bad regex, …) are reported in the
panel instead of silently returning nothing.

## PDFs

PDF text is extracted locally (no dependency, no network): content
streams are inflated and the strings they show are indexed like note
body text. Limits, honestly: encrypted PDFs, scanned-image PDFs (no
OCR), and fonts whose glyphs need a `/ToUnicode` map to recover
characters yield little or no text; those PDFs remain findable by file
name. Clicking a PDF result previews its extracted text, with a button
to open the real file in the default app. Files over 32 MB are skipped
for indexing.

## Why not tantivy?

Tantivy was evaluated and rejected for this: it would add ~30 crates
and an on-disk segment store inside the vault, and its query layer
still cannot express the Obsidian operators above — those need a
custom evaluator over note structure regardless. The vault index
already holds every note in RAM, so a BM25 inverted index over it
(`app/src/search.rs`) gives the same ranking with no new dependency
and incremental, persisted statistics.
