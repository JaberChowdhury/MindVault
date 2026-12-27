# Link bucket

Built-in plugin **Link bucket** (`link-bucket`, Settings → Core
plugins, on by default; off = topbar button gone, commands refuse).
Pure logic in `crates/feat-links`, wiring in
`app/src/app/feat_web_pane.rs`, fetching/extraction reused from
`crates/feat-clipper` (SSRF-guarded, capped, no JS rendering).

## Use

Two clicks: the **bookmark-plus button, first in the top-right
topbar cluster** (or **Ctrl+Shift+L** / *Save link to bucket…*),
then **Save link**. The input is pre-seeded when the clipboard
already holds a URL. The modal closes instantly; fetching happens
in the background with a toast when the note lands.

## Where links live

```text
links/
  index.md                      auto-regenerated table (date/title/description/status)
  2026-12-27-article-title.md   one note per link
  assets/                       hero + body images, downloaded local
.mindvault/link-queue.json      persisted fetch/retry queue
```

Each note carries frontmatter `title`, `url`, `date`,
`description`, `site`, `author`, `tags: [link]`, `status`
(`unread` / `read` / `archived`), then the hero image, description
and readable article body. Notes are ordinary vault markdown, so
search, graph, Dataview and backlinks see them. The modal lists
recent links with **Open / Mark read / Archive**; *Open link
bucket* opens `links/index.md`.

## It should not fail

- The URL is written to the persisted queue **before** any
  network work, so closing the app loses nothing.
- A failed fetch still writes a link-only note (`fetch_error:` in
  frontmatter, status `unread`) and the queue retries with
  backoff (1m → 5m → 15m → 1h), on a timer and whenever the
  bucket is opened. A later success overwrites the fallback note
  in place, keeping its filename and read/archive status.
- Duplicates are detected on a normalized URL (tracking
  parameters, fragment, case, trailing slash ignored) and open
  the existing note instead of saving twice.
- Private/local addresses are refused by the clipper's SSRF
  guard; page/image size caps apply; image failures keep the
  remote URL and never fail the save.

## Honest limits

- No JavaScript rendering: JS-only pages may extract little; the
  link-only fallback + retry still applies.
- Paywalled/login pages save whatever is publicly readable.
- Retry runs while the app is open (timer + on bucket open);
  queued links resume on next launch via the persisted queue.
