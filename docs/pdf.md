# PDF viewer and export

## Viewer

Clicking a PDF in the explorer, a `[[file.pdf]]` wikilink, a search
hit, or a canvas file card opens the in-app PDF viewer in the editor
area (the same pane model as canvas/base/image previews; attachments
are not notes, so they do not enter the note tab strip).

Pages are rasterized for real with **hayro**, a pure-Rust PDF
renderer (no pdfium/native library; standard-14 fonts and CMaps are
embedded, so unembedded-font PDFs still paint offline).

- Previous/next, jump-to-page, zoom out/in, click the zoom label for
  fit-width (50%–300% steps).
- Thumbnail rail (first 24 pages; the rail says when capped).
- Search in PDF over the text layer: hit counts and snippets per
  page, click a result to jump. Hits are **not** highlighted on the
  rendered page.
- Text-layer toggle and copy-page-text. There is no drag-select over
  the raster page.
- `![[file.pdf#page=3]]` embeds paint page 3; clicking opens the
  viewer at that page. `[[file.pdf#page=3]]` opens there directly.
- Encrypted, damaged, oversized (>64 MiB), or unrenderable PDFs fall
  back to extracted text with the reason shown, plus
  open-in-default-app.

## Export: presets, batch, book

Export PDF (command palette: "Export to PDF") gains:

- **Template presets** on the Style tab — Default, Academic,
  Compact, Book, Presentation. One click sets theme, page size,
  orientation, alignment, TOC, fonts, size, line height and margins.
  The preset, batch scope and mode persist write-through with the
  other PDF settings.
- **Batch / Book tab** (or command "Export folder / vault to PDF"):
  scope is the current note's folder (subfolders included) or the
  whole vault, with a live note list and counts.
  - *One PDF per note*: pick a folder; vault folder structure is
    mirrored; existing PDFs there are overwritten.
  - *Book*: one combined PDF — a generated contents page listing
    each note with its exact start page, every note starting on a
    fresh page, and PDF bookmarks per note. Notes go through the
    same export pipeline as single-note export (vector mermaid,
    lossless code), then are merged with lopdf.

Failures are per-note: the status line reports how many PDFs/pages
were written and names any notes that failed.

## Export: password lock (Security tab)

The export dialog's **Security** tab encrypts the exported PDF with
**AES-256, PDF 2.0 security handler revision 6** (V5/R6). Off by
default; plain exports are unchanged.

- **Open password** (user password): required to open the file.
  Confirm field, show/hide, and a strength hint. Leave it empty for
  a permissions-only lock that opens without asking.
- **Owner password**: lifts the permission restrictions. Leave empty
  to reuse the open password.
- **Permissions**: allow printing / copying text / editing. Honoured
  by compliant readers; the open password is the real lock.
- The password is **never saved**: it lives in the dialog's secure
  fields for one export and is cleared after a successful export.
  Nothing is written to vault config.
- Applies to single-note export, batch (each file), and book (the
  merged file). Passwords are UTF-8, max 127 bytes (the R6 limit).
