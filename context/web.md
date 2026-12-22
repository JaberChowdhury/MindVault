# Web version — decision and what shipped (Wave 12)

## The question

Roadmap: "Web version — WASM editor/markdown". Two candidate shapes:

1. **The whole GPUI app compiled to `wasm32`.** Bezel/GPUI has a web
   backend upstream, but this vendored stack is native-shaped: the
   vault is a filesystem folder (`std::fs` everywhere), fetching
   shells out to `curl`, git/ffmpeg/pandoc are subprocesses, secrets
   go to the OS keyring, the terminal is a PTY, file watching is
   `notify`. A browser build would need a virtual filesystem +
   OPFS/File System Access story for the vault, replacements for
   every subprocess, and a GPUI web backend this fork does not
   vendor (same situation as bezel-browser, see
   `context/web-viewer-decision.md`). That is a port, not a build
   flag, and faking it would produce a demo that cannot open a real
   vault.
2. **A web app generated from the vault** (chosen): one
   self-contained HTML file with the vault's notes embedded, a
   markdown editor, live preview, search, and `localStorage`
   persistence — plus proof that the markdown core itself compiles
   to WASM for the day shape 1 becomes feasible.

## What shipped

- **"Export vault as web app (single file)…"** — export dialog row
  and palette command `export-web-app`
  (`app/src/web_app.rs` + `app/src/web_app_shell.html`, wired in
  `app/src/app/export_pane.rs`). The generated file:
  - works offline from disk, no server, no network, no external
    references;
  - lists/searches notes, edit/split/preview modes, new note,
    import `.md`, download `.md`, revert;
  - persists edits/new notes to `localStorage` keyed by vault name
    + note path (Ctrl/Cmd+S says exactly that — writing back to
    the vault folder is download + replace, honestly labelled);
  - renders every unedited note's preview with the **real desktop
    export renderer** (`export::markdown_to_html_body`, wikilinks
    resolved to in-app routes), embedded at export time;
  - re-renders *edited* text with a small JS markdown subset in
    the shell (headings, emphasis, code, lists/tasks, tables,
    quotes, links/images with a URL allowlist, wikilinks). The
    page footer discloses this divergence. Note content is
    HTML-escaped before any transform, and the embedded JSON is
    `</script>`-escaped, so a hostile note cannot script the page.
- **WASM markdown core spike** (`web/`, standalone crate, not a
  workspace member): `pulldown-cmark` (already a desktop dep) →
  `wasm32-unknown-unknown`, raw C ABI (`mv_alloc`/`mv_render`/
  `mv_result_len`/`mv_free`), no wasm-bindgen, raw HTML escaped.
  `web/index.html` is a minimal editor shell over it. Verified
  2026-12-22: native tests pass, release `.wasm` is 226,015 bytes,
  and the artifact renders correctly under Node's WebAssembly
  runtime (raw HTML escaped).
  `web/build.sh` builds and copies the `.wasm`. This proves the
  rendering core is portable; it is **not yet wired into the
  generated web app** (that needs the export to embed a prebuilt
  `.wasm` as base64 — a release-pipeline decision, since the
  desktop binary would then carry/ship the artifact).

## Web viewer (in-app) — decision implemented earlier, re-verified

`context/web-viewer-decision.md` (Wave 10) already implemented the
decision: bezel-browser is Linux-disabled/not vendored, so the app
ships a reader-mode pane (fetch via system `curl` with
http/https-only guardrails, readability-style extraction, sanitize
by construction — no JS ever runs — save-as-note clip, link
preview cards, offline cache in `<vault>/.mindvault/cache/web/`).
Wave 12 re-verified it in place rather than rebuilding it; the
screenshot `wave12-shots/web.png` is that pane seeded through the
real extractor. Known gaps remain as documented there (no JS/forms/
logins, overlay pane not a tab, heuristic extraction).

## Not claimed / future work

- No hosted/sync web version; the generated file is per-vault and
  browser-local. Multi-device editing is the sync worker's story.
- No WYSIWYG/live-preview editor in the browser — textarea +
  preview. The GPUI editor core is not WASM-portable as vendored.
- Embedding the WASM renderer into the generated file (replacing
  the JS subset) once a prebuilt artifact can ship with releases.
- File System Access API write-back to the vault folder
  (Chromium-only; would make download/replace unnecessary there).
