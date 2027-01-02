# Optional web features: clipper, citations, share

Three built-in plugins (Settings → Core plugins, on by default,
off = commands refuse and the modal closes): **Web clipper**
(`web-clipper`), **Citations** (`citations`), **Share note**
(`share-note`). Pure logic in `crates/feat-clipper`,
`crates/feat-citation`, `crates/feat-share`; thin wiring in
`app/src/app/feat_web_pane.rs`. No new external dependencies:
fetching/uploading shells out to the system `curl`, the app's
established pattern (web viewer, AI, sync).

## Web clipper

- Command **Clip URL…** (or `mindvault://clip?url=…`, which only
  prefills the modal — a URI never fetches silently).
- **Bookmarklet**: *Copy clip bookmarklet* puts a
  `javascript:` bookmark on the clipboard that sends the current
  page to `mindvault://clip?url=…`. There is deliberately **no
  localhost HTTP endpoint**: no listening socket, no token to leak,
  and the OS mediates the handoff.
- SSRF guard: http(s) only, no embedded credentials; the host is
  resolved and **every** answer must be a public address (private,
  loopback, link-local incl. cloud metadata, CGNAT, multicast,
  documentation, ULA, IPv4-mapped forms refused); curl is pinned to
  a validated address with `--resolve` (DNS-rebinding cannot swap
  the target); redirects are followed manually (max 5), each hop
  re-checked; 5 MiB / 20 s caps; content-type must be HTML/text.
- Extraction is readability-*ish* heuristics (drop
  nav/header/footer/aside/ads/share/comments chrome, prefer the
  largest `<article>`/`<main>`), converted to markdown with
  headings, lists, quotes, code, tables, links, images. Images
  download into the attachments folder (max 20, 10 MiB each,
  40 MiB total; failures keep the remote URL). Frontmatter records
  `title`, `source`, `author`, `site`, `clipped`, `tags: [clipping]`.
- Limit: no JavaScript runs, so JS-rendered pages clip poorly. The
  source URL is always in the note.

## Citations

- Command **Insert citation…**: DOI, arXiv id, ISBN (checksum
  validated) or URL. Metadata from Crossref / arXiv / OpenLibrary
  (fixed HTTPS hosts; the identifier is percent-encoded). A bare
  URL has no metadata API, so it becomes a `@misc` entry titled
  from the page (fetched through the clipper's SSRF guard).
- Appends to `references.bib` in the vault root, deduped by
  DOI/arXiv/ISBN (re-citing reuses the existing citekey), and
  inserts `[@citekey]` at the caret.
- **Insert reference list** renders `## References` for the keys
  cited in the note; missing keys are marked, not hidden.
- Limit: OpenLibrary's ISBN endpoint returns author keys without
  names, so book authors may be omitted rather than guessed.

## Share note

- Command **Share note…**: the active note as one standalone HTML
  document (local images embedded; external scripts/styles/images/
  iframes/CSS imports stripped and counted). **Copy HTML** works
  with no account at all — host it anywhere.
- Optional GitHub gist upload with the user's own token (gist
  scope), stored only in the OS keychain (`share:github-token`),
  never in the vault and never in process argv. Gists are created
  **secret** (unlisted — anyone with the link can read).
- **Expiry/revoke**: choose Never / 1 hour / 1, 7 or 30 days in
  the modal (default 7 days). Gists never expire server-side, so
  MindVault records every shared gist in `.mindvault/share.json`
  and deletes expired ones on vault open and hourly while running
  (the expiry is also in the gist description). Honest limit: if
  MindVault never runs again, the gist stays until deleted by
  hand. **Delete gist** revokes immediately.
- Upload-hook config shape exists in `feat-share`
  (`UploadHook`, `{file}` placeholder) but the app does not execute
  hooks yet; local copy + gist are the supported routes.
