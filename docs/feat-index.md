# Index features: OCR search, related + suggested links, duplicate merge

Three optional core plugins (Settings → Core plugins), on by default.
Off means: commands refuse, surfaces close, and no background work runs.

## OCR search (`ocr-search`, crate `feat-ocr`)

MindVault does **not** bundle an OCR engine. If `tesseract` is on the
PATH, image attachments are OCR'd in the background (bounded batches)
and the text is cached by content hash in `.mindvault/ocr-cache.json`,
so each distinct file is OCR'd once. Hits appear in the search panel
under "In attachments" with a snippet; clicking opens the image/PDF.
PDFs contribute their embedded text layer (the existing extractor);
scanned PDFs with no text layer are **not** OCR'd (no page
rasterisation). Without tesseract, Settings → Core plugins → OCR
search says so and tells you to install it; nothing runs.

Command: "Scan attachments for OCR search" forces a pass.

## Related + suggested links (`related-notes`, crate `feat-related`)

The Related panel ranks notes by TF-IDF cosine over shared vocabulary
(on-device; shared words, not meaning — synonyms do not meet) and now
also offers **suggested wikilinks**: unlinked mentions of another
note's title/alias. Accept inserts `[[Title]]` (keeping the mention
as display text when it differs) as an ordinary edit; Dismiss is
persisted in `.mindvault/link-suggestions.json`. Nothing is ever
linked automatically. Mentions inside existing links, code, and URLs
are not suggested; titles under 3 characters are skipped.

## Duplicate merge (`duplicate-merge`, crate `feat-duplicates`)

"Find duplicate notes" lists pairs sharing ≥50% of their word-3-gram
phrasing (Jaccard) — drifted copies, not merely same-topic notes —
with a side-by-side preview and line-diff summary. Merging is
confirm-first: the first note keeps its title/path and gains the
other's unique lines under "Merged from …", wikilinks to the loser
are rewritten vault-wide (alias/fragment preserved), the loser goes
to the OS trash, and an undo manifest with every original is written
to `.mindvault/merge-undo/<timestamp>.json` before anything changes.
