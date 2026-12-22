# Publish + `mindvault://` URI scheme (Wave 12)

## Publish

**Publish static site…** (command palette) or the CLI:

```sh
mindvault publish                          # whole vault -> ./mindvault-site
mindvault publish --folder Blog --output site --theme dark
mindvault publish "Release plan" Ideas --output site
mindvault publish --only-published --preview
```

Selection: whole vault, one folder, or ticked notes (dialog) /
positional notes (CLI). Notes with `publish: false` frontmatter are
always excluded; `--only-published` requires `publish: true`.

The output folder is deployable as-is on any static host (GitHub
Pages, Netlify, nginx, S3): one HTML page per note (folder structure
preserved), resolved `[[wikilinks]]` (unresolved ones render as text
and are counted), a **Backlinks** section per page, `graph.html` +
`graph.json`, client search (`search-index.json` + `search.js`, no
server needed), `style.css` with light/dark themes (`auto` follows
the reader's `prefers-color-scheme`; the Theme button stores the
reader's choice), `404.html`, `sitemap.xml`. Referenced images are
copied into the site (or embedded as data URIs, per the export
setting). There is no MindVault hosting — publishing writes a folder.

**Preview** serves the published folder on `127.0.0.1` (dialog button,
"preview after publish" setting, or CLI `--preview`, which blocks
until Ctrl-C). The preview server is read-only and traversal-guarded.

Publish settings (scope, theme, preview) are write-through: changing
them in the dialog persists immediately.

## URI scheme

| URI | Effect |
| --- | --- |
| `mindvault://open?vault=<name\|path>&file=<rel path\|title>[&heading=<text>][&block=<id>][&new-tab=true]` | Open a note, optionally jumping to a heading/block. `#Heading` fragment also works. |
| `mindvault://vault?vault=<name\|path>` | Open/switch to a vault without naming a note. |
| `mindvault://search?vault=…&query=<text>` | Open search with the query. |
| `mindvault://daily?vault=…[&date=YYYY-MM-DD]` | Open (creating if needed) the daily note. |
| `mindvault://new?vault=…&name=<title>[&folder=<rel>][&content=<md>][&append=true]` | Create a note with content. Refuses to overwrite unless `append=true`. |

`vault=` matches the open vault's name, a recent vault's folder
name, or an absolute path; an unknown vault is an error notice,
never a silent open in the wrong vault. `file=` is a vault-relative
path (`.md` optional) or a unique note title.

x-callback-url is supported both ways: the
`mindvault://x-callback-url/<action>?…` spelling parses, and
`x-source` / `x-success` / `x-error` parameters are honoured — after
routing, `x-success` opens with `file=` appended when a note was
landed on; on failure `x-error` opens with `errorCode` /
`errorMessage`. Callbacks into `mindvault://` itself are refused.

Parse without the GUI: `mindvault uri 'mindvault://open?file=Plan' [--json]`.

### Registration

- **Linux**: `mindvault uri --register [--exec <gui-binary>]` writes
  `~/.local/share/applications/mindvault.desktop` claiming
  `x-scheme-handler/mindvault` (template in
  `packaging/linux/mindvault.desktop`); run the printed
  `xdg-mime default …` command to make it the default handler. The
  GUI binary takes the URI as its `%u` argument.
- **macOS** (not implemented/tested): needs a `CFBundleURLTypes`
  entry (`CFBundleURLSchemes: [mindvault]`) in the app bundle's
  `Info.plist` plus handling of the `kAEGetURL` Apple Event — GPUI
  does not currently surface URL-open events to the app, so this
  waits on packaging + platform work.
- **Windows** (not implemented/tested): needs
  `HKCU\Software\Classes\mindvault` registry keys
  (`URL Protocol`, `shell\open\command` = `"<exe>" "%1"`), normally
  written by an installer; the `%1` argument route in the GUI
  binary already parses the same way as Linux `%u`.

Single instance: the first GUI process publishes a loopback
handoff (`instance.json` in the config directory, token-gated);
later launches — OS URI handler, app icon, or `mindvault open`
(bare `mindvault` means the same) — forward their request to the
running app, which activates its window and routes the URI,
instead of starting a second copy. `mindvault open [vault-dir |
note]` resolves a directory as the vault and a note
title/path/alias (or existing `.md` file) as the note to open,
respecting `--vault`.
