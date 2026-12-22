# Web viewer decision — reader mode, not an embedded browser (Wave 10)

## Constraint

Bezel's browser crate (`crates/browser`, wry/WebView) is **not vendored**:
it is disabled on Linux upstream (macOS/Windows/web only) and drags
webview2/objc2 dependencies — see `context/bezel-sync-notes.md`. MindVault's
primary platform here is Linux, so an embedded real browser is not
available without forking wry/webkit2gtk ourselves. We do not claim
otherwise anywhere in the UI: the pane is labelled "Web viewer (reader)"
and every page carries an "Open in browser" button.

## Decision: reader-mode viewer + link preview cards

1. **Reader pane** (`app/src/web.rs` + `app/src/app/web_pane.rs`): fetch the
   page, extract the readable article (title, byline, site, headings,
   paragraphs with inline links/emphasis, quotes, lists, code, images),
   and paint it as a markdown-ish page in the editor area — the same
   overlay-pane shape as canvas/graph/base/drawing. Back/forward/reload,
   an address field, open-external, bookmark, and "Save as note" (clip:
   frontmatter `title`/`source`/`author`/`clipped` + markdown body).
   Plain click on an in-article link navigates the reader; Ctrl/Cmd+click
   sends it to the system browser.
2. **Link preview cards**: bezel-markdown already paints bookmark blocks
   and web-link hover cards, and exposes `Links::preview` for the host to
   supply title/description/image/icon — the app simply never implemented
   it, so cards showed only the host. Wave 10 implements it: metadata is
   fetched asynchronously, cached offline-first (below), and repainted
   when it lands. Paste-a-URL → "Create bookmark" already existed in the
   editor; those cards are now enriched. Web bookmarks in the Bookmarks
   pane (`BookmarkTarget::Url`) show the cached title and open the reader.
3. **Ctrl/Cmd+click a web link** in a note opens the reader instead of the
   system browser (Settings → Editor → Links, on by default; plain click
   is unchanged). This needed click modifiers, which gpui's
   `InteractiveText` does not report: vendored bezel-markdown now records
   the press modifiers (`Link::modifiers`) — a local vendored change in
   the established style, to reapply on the next Bezel sync.

## Fetching: curl subprocess, honestly

`Cargo.lock` contains no HTTP client (no ureq/reqwest/hyper/curl crate).
Adding one (ureq + rustls) is a dependency decision for the coordinator;
until then fetching shells out to the system `curl` — the same pattern as
`git.rs` shelling out to `git`. Guardrails: http/https only
(`--proto`/`--proto-redir`), 20 s timeout, 5 MB cap, `-q` (no user curl
config), URL passed after `--`, redirects followed, final URL + status +
content-type reported back. If `curl` is missing the pane says so instead
of failing silently. Non-HTML responses are refused with the content type
named; nothing is executed — extraction is a hand-rolled, dependency-free
HTML walk (script/style/nav/aside/form subtrees dropped, no JS ever runs).

## Cache: offline-first, in the vault

`<vault>/.mindvault/cache/web/<fnv1a64(url)>.json` holds the preview
metadata and, once read, the extracted article. Cards paint from cache
before any network; the reader paints the cached article instantly and
marks it "cached copy" (Reload refetches). Previews refresh after 7 days;
failures are remembered for the session so a dead host is not retried on
every repaint. Fetching previews can be turned off entirely
(Settings → Editor → Links → "Fetch link previews") — cards then show the
host only and no request is made until the user opens the reader.

## Known gaps (not faked)

- No JavaScript, no forms, no logins, no video/audio playback, no
  interactive pages — reader extraction only. "Open in browser" is the
  escape hatch, always visible.
- The reader is an overlay pane like graph/canvas, not a tab in the tab
  strip (tabs are `Strip<NoteId>`); one reader at a time, its own
  back/forward history. Tab-strip integration is future work.
- Extraction is heuristic (article/main scoring + boilerplate stripping),
  not Mozilla Readability; some pages will extract poorly. The clip keeps
  the source URL so nothing is lost.
- Images paint from their remote URL via gpui's image loading; they are
  not downloaded into the vault (clips reference remote images).
- Favicon/og:image URLs are handed to gpui as-is; formats gpui cannot
  decode fall back to the host-initial mark.
