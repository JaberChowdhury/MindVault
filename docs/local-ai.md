# Local-first AI (related notes)

MindVault's local AI is **fully on-device**: no cloud, no account, no
network request, no API key. It powers the **Related** tab in the right
sidebar (ribbon sparkles icon, or the *Show related notes* command),
which lists notes related to the open one with a similarity percentage
and the shared terms behind each row. Clicking a row opens that note.

## What it actually is (honest version)

There is no bundled neural network. Each note is embedded as a
384-dimension **signed hashing TF-IDF vector**, computed locally:

- Unicode alphanumeric tokens, lower-cased, small English stop-word
  list removed, light suffix stemming (`notes`/`noted`/`noting` meet);
- word unigrams, adjacent bigrams, and character trigrams hashed
  (FNV-1a, signed) into 384 buckets; fenced code blocks are skipped;
- sublinear term frequency, smoothed inverse document frequency,
  title terms weighted ×3, L2-normalised — similarity is cosine.

That is good at shared vocabulary and phrasing: related notes,
near-duplicates, "more like this". It is **not** semantic
understanding — synonyms with no shared stems (`car` / `automobile`)
do not meet, and the pane says so. A real on-device embedding model
would need bundled weights plus an inference runtime; the
`EmbeddingIndex` API in `app/src/local_ai.rs` (including a
query-embedding `search`) is the seam it would slot into, and is what
semantic search / auto-tagging suggestions build on next.

## Index, persistence, privacy

- The index is built lazily when the Related pane first paints, then
  kept in sync **incrementally**: only notes whose content hash
  changed are re-embedded; unchanged note bodies are not even cloned.
- It persists to `<vault>/.mindvault/local-ai-index.json` (atomic
  write) so reopening a vault does not re-embed unchanged notes.
  The file stores per-note hashes, sparse hashed term counts and top
  terms — **never note text**. Deleting it is always safe; it rebuilds.
- Live (open/dirty/untitled) buffers are embedded from their current
  text, so related rows track edits before saving.
- Settings → General → Local AI → *Related notes (on-device)* turns
  it off (write-through, all vaults): indexing stops and the pane
  empties. The cached index file is left in place for re-enabling;
  delete `.mindvault/local-ai-index.json` to remove it.

## Limits

- English stop-words/stemming only; other languages still embed by
  shared tokens and trigrams, just without stemming.
- Notes are embedded from their first 256 KiB.
- Hash collisions add a little noise at 384 dimensions; scores are
  relative rankings, not probabilities.
