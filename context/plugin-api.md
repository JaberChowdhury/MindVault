# MindVault plugin API — design doc + host v1 (Wave 6)

Status: **host v1 implemented** (`app/src/plugins.rs`, Settings → Plugins,
example in `app/examples/plugins/word-count/`). This doc is the design
record: why QuickJS, the capability model, the API surface, the safety
story, and the GPUI Kit migration-spike decision input that had to be
settled before committing to a host API shape.

## 1. Decision: QuickJS (rquickjs), own host — not WASM, not dylib

| Option | Verdict |
|---|---|
| **QuickJS via `rquickjs` 0.15 (MIT)** | **Chosen.** Obsidian plugin authors write JS/TS; DataviewJS/Templater-JS expectations are JS. Tiny embed (QuickJS-NG, ES2020), no DOM, deterministic refcount GC, per-runtime memory/stack limits and an interrupt handler for deadlines. Matches the gpui-shell pattern (below) without depending on it. |
| WASM components (wasmtime) | Strongest sandbox, language-agnostic, but: heavy runtime in the binary, slow author iteration (compile step, component-model tooling), immature UI story, and it shuts out the exact audience (Obsidian's JS authors). Revisit as a *second* runtime for compute plugins (linters/exporters) if demand appears; the capability model below is runtime-agnostic on purpose. |
| Native Rust dylib | No. ABI instability + no sandbox = security non-starter. |
| Rhai / Lua | Fine for user macros, too niche for a plugin ecosystem. Not needed yet. |

### gpui-shell pattern (what we borrowed, what we didn't)

Longbridge's `gpui-shell` (part of GPUI Kit) is the reference design:
a shipped Rust host loads panels/business logic as QuickJS scripts,
capability grants are controlled by the host, plugins get dockable
panels and hot reload, and the host generates `.d.ts` for authors.
It is milestone M0 / feasibility, not a stable interface, and it is
tied to GPUI Kit on official `gpui` (see §7).

Borrowed: QuickJS + host-controlled capability grants + declarative
registrations (commands/ribbon/settings are data the host renders,
never plugin-painted GPUI elements). Not borrowed: the crate itself
(M0, wrong GPUI family), dockable JS panels (v2+; needs a declarative
element-tree protocol), hot reload (v1 has explicit Rescan).

## 2. Where plugins live

```
<vault>/.mindvault/plugins/<plugin-id>/
  manifest.json   (required)
  main.js         (required, name overridable via manifest "main")
  README.md       (optional, ignored by host)
```

Per-vault, like Obsidian's `.obsidian/plugins/`: a vault carries its
plugins, and enabling a plugin in one vault never enables it in
another. `.mindvault/` is already skipped by the vault scan, index
and watcher, so plugin files never appear as notes and plugin writes
to notes go through the same watcher path as any external edit.

`manifest.json`:

```json
{
  "id": "word-count",
  "name": "Word Count",
  "version": "1.0.0",
  "description": "Counts words in the active note.",
  "author": "MindVault",
  "main": "main.js",
  "permissions": ["read-notes", "commands", "ribbon", "settings"]
}
```

Validation (a bad plugin is a listed error, never a crash): `id` is a
slug (`[a-z0-9][a-z0-9-_]*`, ≤64 chars) and must equal the directory
name; `main` must be a plain file name inside the plugin directory
(no `..`, no absolute paths, no subdirectories in v1); manifest ≤
64 KiB, `main.js` ≤ 1 MiB; unknown permission strings are an error,
not silently ignored. Duplicate ids cannot occur (directory names).

## 3. Capability model

Declared ≠ granted ≠ effective. A plugin *declares* permissions in
its manifest; the user *grants* a subset per vault (persisted in
`<vault>/.mindvault/state.json` under `plugins`); the host enforces
**effective = declared ∩ granted** on every API call, at call time —
revoking a grant in Settings takes effect on the next call, and
reloading is not required for revocation to bite (the host reloads
anyway so registrations match).

| Permission | Gates |
|---|---|
| `read-notes` | `vault.listNotes()`, `vault.readNote()`, `workspace.activeNote()`, `editor.getSelection()`, `editor.getValue()`, `editor.getCursor()` |
| `write-notes` | `vault.writeNote()`, `vault.createNote()`, `vault.appendNote()` |
| `editor-write` | `editor.insertAtCursor()`, `editor.replaceSelection()`, `editor.setCursor()`, `editor.setSelection()` — live-buffer edits, one undo step (2026-12-26, see `context/plugin-system-spike.md`) |
| `commands` | `commands.register()` |
| `ribbon` | `ribbon.add()` |
| `settings` | `settings.register()`, `settings.get()`, `settings.set()` |
| `network` | Reserved. **Off by default, never auto-granted.** v1 ships no network API at all (`fetch` does not exist); the grant is recorded so the consent UX and persistence shape are settled before any network surface lands. Settings labels it as such — no fake capability. |
| `secrets` | `secrets.get/set/delete/has()` — OS-keychain storage namespaced per plugin+vault (§8). **Never auto-granted**, like `network`: the two capabilities that reach outside the vault each need their own explicit toggle. |

Defaults, the safety-critical part:

- **Plugins are disabled by default.** Discovering a plugin folder
  runs nothing. The user enables each plugin explicitly in
  Settings → Plugins (Obsidian's restricted mode, per-plugin).
- Enabling grants the declared permissions **except `network` and
  `secrets`**, which each need their own separate toggle. Every
  permission is also individually toggleable after enabling.
- **Safe mode** (Settings → Plugins, persisted per vault): when on,
  no plugin code runs at all, whatever is enabled. This is the
  escape hatch for a vault that crashes or misbehaves — flip it,
  restart/reload, bisect by re-enabling.
- `mindvault.notice(msg)` and `console.log` need no permission:
  a status-bar message and a log line are the harmless floor every
  plugin gets. Notices are truncated; logs are capped per plugin.

## 4. Sandbox

- One `rquickjs` `Runtime` + `Context` **per plugin**: no shared
  globals, one plugin cannot see or pollute another's heap, and
  disabling a plugin drops its runtime wholesale.
- The context contains only ECMAScript intrinsics plus what the host
  injects (`mindvault`, `console`, `module`/`exports` shims). There
  is **no** `require`, no `import` loader (the crate is built
  without the loader feature), no `fetch`, no filesystem, no
  process, no timers in v1. The only way out of the sandbox is the
  capability-gated `mindvault.*` API.
- Resource limits per runtime: 32 MiB memory limit, bounded stack,
  and an interrupt-handler deadline on every host-initiated call
  (load/onload 2 s, command/post-processor/fence 1 s). A plugin in
  an infinite loop is interrupted and reported, not hung on.
- Note paths from JS are vault-relative `.md` paths only, validated
  component-by-component: no absolute paths, no `..`, no hidden
  components (so `.mindvault/` itself is unreachable), and the
  canonicalized parent must stay inside the canonicalized vault
  (symlink escapes refused). Writes are atomic (same `save.rs`
  helper as the app) and size-capped.
- **Note-embedded JS is never evaluated.** `dataviewjs` fences
  already render an honest refusal; plugin post-processors and
  fence handlers receive note *text* as data and return text —
  the host never `eval`s anything that came out of a note. The only
  code that runs is `main.js` of a plugin the user enabled.
  (A plugin may `eval` its own strings; that is its own code in
  its own sandbox and gains it nothing.)
- Plugin errors (load, command, post-processor) are caught, shown
  in Settings → Plugins with the plugin's log, and surfaced as a
  notice. A throwing plugin cannot take the app down; a plugin
  that throws during load is marked failed and its partial
  registrations are discarded.

## 5. API v1 (`main.js`)

Top-level code runs at load; define `onload`/`onunload` globals or
`module.exports = { onload, onunload }`. Registrations normally
happen in `onload`.

```js
function onload() {
  mindvault.commands.register({
    id: "count-words",            // slug; full id plugin:<plugin>:count-words
    title: "Count words in active note",
    callback: () => { /* … */ },
  });
  mindvault.ribbon.add({
    id: "count", icon: "zap",     // host icon name, see below
    title: "Count words",
    command: "count-words",       // one of this plugin's commands
  });
  mindvault.settings.register({
    key: "prefix", title: "Notice prefix", type: "text", default: "Words",
  });
  mindvault.settings.register({
    key: "shout", title: "Shout the result", type: "toggle", default: false,
  });
  mindvault.markdown.registerPostProcessor((markdown, path) => markdown);
  mindvault.markdown.registerFence("wordcount", (code) => "…text…");
}
```

Surface:

- `mindvault.notice(message)` — status-bar notice (truncated).
- `mindvault.vault.listNotes()` → `[{path, title}]` (vault-relative,
  sorted; hidden folders skipped). `read-notes`.
- `mindvault.vault.readNote(path)` → string | null. `read-notes`.
- `mindvault.vault.writeNote(path, content)` /
  `createNote(path, content)` (fails if it exists) /
  `appendNote(path, content)`. `write-notes`. Parent folders are
  created inside the vault. The app refreshes the note/index after
  the call; an open dirty buffer is never silently overwritten
  (the write lands on disk and the existing conflict machinery
  reports it, exactly like an external edit).
- `mindvault.workspace.activeNote()` → `{path, title, content}` |
  null, content being the live buffer (unsaved edits included).
  `read-notes`.
- `mindvault.commands.register({id, title, callback})` — appears in
  the command palette as `<Plugin name>: <title>`. `commands`.
- `mindvault.ribbon.add({id, icon, title, command})` — icon is a
  host icon name (`sparkles`, `zap`, `star`-class names; unknown
  names fall back to `sparkles`), rendered by the host in the
  ribbon; click runs the named command of the same plugin. `ribbon`.
- `mindvault.settings.register({key, title, description?, type,
  default})` with `type: "toggle" | "text"`, rendered by the host
  in Settings → Plugins under the plugin; `settings.get(key)` /
  `settings.set(key, value)` read/write the persisted per-vault
  plugin data. Every change writes through immediately. `settings`.
- `mindvault.markdown.registerPostProcessor(fn)` — `fn(markdown,
  path)` returns replacement markdown or null/undefined to leave it
  unchanged. Applied by the host when a note's markdown is rendered
  for export/preview paths that go through the host transform, and
  chainable across plugins in load order. It is a *text* transform:
  it cannot inject UI or code, and its output is still just
  markdown. (Live editor rendering does not run JS per frame; see
  §6.)
- `mindvault.markdown.registerFence(language, fn)` — claims a
  fenced-code language (not one the app already renders: `tasks`,
  `dataview`, `mermaid`, … are refused); `fn(code)` returns plain
  text painted in a card in place of the fence, cached by code +
  plugin generation so painting never re-runs JS per frame.
- `mindvault.secrets.get(key)` → string | null, `set(key, value)`,
  `delete(key)`, `has(key)` — OS-keychain secrets (§8). `secrets`.
- `console.log/info/warn/error(...)` — captured into the plugin's
  log in Settings.

Deliberately absent in v1: timers, async/Promises across the host
boundary (callbacks are synchronous), DOM/panels, events
(file-opened etc.), network, clipboard, shell. (Editor
caret/selection access landed 2026-12-26 as `mindvault.editor.*`
under `editor-write`; author reference in `docs/plugin-api.md`.) Each is a v2 candidate behind the same capability model;
panels specifically wait for a declarative element-tree protocol so
plugins still never paint GPUI directly.

## 6. Markdown post-processor: what "feasible" meant

The live editor paints Bezel markdown blocks per frame; calling JS
there would put plugin code on the paint path (reentrancy, frame
budget, cache invalidation on every keystroke). So v1 hooks the two
places that are already text-in/text-out and cacheable:

1. **Fence handlers** ride the existing Bezel
   `markdown::AppExt::set_block_renderer` dispatch (the slot Tasks
   already owns and chains Dataview through): a plugin language is
   rendered as a text card, cached like Tasks/Dataview results.
2. **Post-processors** transform markdown source for host-driven
   renders (export/preview transform in `plugins.rs`,
   `apply_post_processors`), never the stored note.

Both keep the invariant that note content is data, never code.

## 7. GPUI Kit migration spike — decision input

Question: stay on Bezel (vendored, `bezel-gpui` 0.4.1) or migrate to
official `gpui` 0.3 + GPUI Kit (`gpui-component`/`gpui-base`/
`gpui-shell`)? This had to be answered before the plugin host,
because gpui-shell would have been the host if we migrated.

Evidence (from `notes/mindvault-extensions-gpui.md` and
`notes/mindvault-bezel-inventory.md`, plus Waves 4–5 outcomes):

- GPUI families are not interchangeable; Kit targets official
  `gpui`, MindVault's whole UI/editor/markdown stack is written
  against the Bezel fork. Migration means rewriting or porting
  ~140k lines of vendored Bezel + every app surface, for gains
  (DataTable, dock, charts, AccessKit) that Waves 4–5 have since
  substantially covered on Bezel (split panes/workspaces, Bases
  table, Canvas, terminal, icon picker all landed).
- Bezel is alive and we are current (0.3.2 / gpui 0.4.1 synced in
  Wave 4); it keeps shipping the pieces we need (canvas, terminal,
  icon_picker were upstream-only at inventory time and are now in).
- gpui-shell, the piece that would change this task, is M0
  feasibility — adopting it now means betting the plugin API on an
  unstable interface *and* paying the migration to reach it.
- AccessKit accessibility is the one Kit advantage with no Bezel
  answer; it does not outweigh a full-stack migration today.

**Recommendation: stay on Bezel.** Build the plugin host ourselves
on rquickjs (this wave), keep the API declarative and
renderer-agnostic so a future migration would re-skin the host, not
redefine the plugin API. Revisit only if Bezel stalls, official
GPUI gains something load-bearing we cannot port, or accessibility
becomes a release blocker — and then as its own spike wave with a
compile-against-Kit branch measuring real breakage, not a leap.

## 8. Secrets (keychain store)

Plugins that talk to services need somewhere for API keys that is
not a note, not plugin settings data in the vault, and not
plaintext anywhere. Host v1 includes the MVP:

- **Backend: the OS credential store** via the `keyring` crate
  (default `v1` feature): macOS Keychain Services, Windows
  Credential Manager, freedesktop Secret Service on Linux
  (`app/src/secrets.rs`). The crate fit cleanly — small API
  (`Entry::new/set_password/get_password/delete_credential`),
  `store_status()` for honest availability reporting, MIT/Apache.
- **Never plaintext in the vault, no silent fallback.** If no OS
  store is available (headless Linux without a Secret Service
  daemon), secret calls fail with an honest error and Settings →
  Plugins says the keychain is unavailable. There is deliberately
  no file fallback in v1: an "encrypted" file whose key sits
  beside it is obfuscation theatre. A passphrase-encrypted local
  store (argon2 + XChaCha20Poly1305, unlock UX, lock-on-idle) is
  the designed fallback, deferred to W12 with the sync/publish
  work that makes it necessary.
- **Capability-gated + namespaced.** `secrets` is a declared
  permission, never auto-granted. The host builds the keychain
  username (`plugin:<vault-fingerprint>:<plugin-id>:<key>`,
  service `mindvault`); the plugin supplies only a slug key, so it
  cannot reach another plugin's or another vault's secrets even
  with the grant. Values are capped at 8 KiB.
- **Key-name index, names only.** Keychains cannot be enumerated
  through this API, so the host records stored key *names* per
  plugin in `.mindvault/state.json` (`plugins.secret_keys`) —
  metadata like `api-key`, never values. That powers Settings →
  Plugins listing + per-secret deletion (works while the plugin is
  disabled). Moving the index out of the vault (global state) is a
  W12 privacy refinement; names in a synced vault are the accepted
  v1 trade-off, documented here and in the UI.
- **App's own secrets** (future AI/sync API keys) will use the
  same `secrets.rs` store under different usernames; the trait
  (`SecretStore`) is the seam, with an in-memory backend for tests
  so CI never touches a real keychain.

Deferred to W12: passphrase-encrypted local fallback + unlock UX,
global (non-vault) key-name index, secret rotation/expiry prompts,
and per-secret access confirmation for high-value keys.

## 9. Lifecycle

Discover (scan manifests) → user enables → load (fresh runtime,
inject API, eval `main.js`, call `onload`) → registrations live in
palette/ribbon/settings/fences → disable/safe-mode/vault-switch
(call `onunload` best-effort, drop runtime, registrations vanish).
Rescan re-discovers and reloads enabled plugins. Settings data and
grants persist per vault across restarts; a plugin folder removed
by hand keeps its persisted grants/data (harmless, and reinstalling
restores them) but loads nothing. **Uninstall** in Settings is the
explicit path: folder, keychain secrets, and every persisted
decision about the plugin are deleted.

## 10. Example plugin

`app/examples/plugins/word-count/` — declares
`read-notes + commands + ribbon + settings` (no write, no network),
registers a palette command + ribbon button that count words in the
active note, a text + toggle setting that shape the notice, a
`wordcount` fence handler, and a post-processor. Settings → Plugins
has **Install example plugin**, which copies it into the open vault
(refusing to overwrite) — then enable it like any other plugin.
It is also loaded from a temp vault in the host tests.

## 11. Registry / browser (Wave 12)

Settings → Community plugins is now a browser, not just a list
(`app/src/plugin_registry.rs` + the tab in `settings.rs`):

- **Registry index**: a JSON document at a user-configured https URL
  (per vault, write-through; no default registry ships yet, and the
  UI says so): `{"plugins": [{"id", "name", "version",
  "description", "author", "homepage", "download_url",
  "permissions": [...]}]}` (a bare array also parses). Invalid rows
  are skipped with a count, duplicate ids keep the first, search
  filters id/name/description/author, and entries show declared
  capabilities as chips before anything is downloaded. A registry
  version newer than the installed one surfaces as an update on both
  the registry card and the installed card.
- **Install sources**: registry entry, direct https `.zip` URL,
  local folder, local `.zip`, and the bundled example. Fetches shell
  out to system `curl` like the web viewer (https only, http on
  loopback for local registry development; redirects pinned to
  http(s), size/time capped). Zip reading is hand-rolled
  (stored/deflate via the already-vendored `flate2`): entry names
  are containment-checked, symlinks/hidden components refused,
  CRC-32 verified, count/size caps enforced before and during
  inflation, and a single wrapping top folder (GitHub archives) is
  stripped. Folder installs refuse symlinks. Packages are capped at
  128 files / 8 MB unpacked / 1 MB `main.js`.
- **Manifest validation** is shared between install and discovery
  and now also checks: version is `x.y.z[-pre]`, name/description/
  author length caps, no duplicate permissions, `main` is a plain
  `.js` file name that exists in the package, optional `homepage`
  (https/loopback) and `min_app_version` (version-shaped; recorded
  and validated, not yet enforced against the app version).
- **Install/update mechanics**: files land in a staging folder under
  `.mindvault/plugins/` and are rename-swapped into place; a failed
  update restores the previous folder. Installing never runs code:
  fresh installs start disabled, updates keep the enable decision
  and intersect grants with the new declared set (newly declared
  permissions start ungranted), safe mode is untouched. Provenance
  (`kind` + origin path/URL + version) persists per vault in
  `plugins.sources` and powers per-plugin **Update** (registry
  first, else re-fetch/re-copy the recorded origin).
- **Uninstall**: two-click confirm; deletes the folder (canonical
  containment checked), its OS-keychain secrets, and all persisted
  decisions/data for the plugin.

Not yet: a hosted default registry, signature/checksum verification
of packages (the manifest id is pinned to the picked entry, but
authenticity rests on https + the registry you chose), and
`min_app_version` enforcement.
