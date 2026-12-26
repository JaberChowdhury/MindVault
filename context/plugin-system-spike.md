# Plugin system spike — gpui-shell vs own host (2026-12-26)

MD directed plugin support and asked specifically about
gpui-kit/`gpui-shell`. This is the audit + decision record. The
design record for the host itself is `context/plugin-api.md`; the
author-facing reference is `docs/plugin-api.md`.

## Finding: Bezel does not use gpui-kit under the hood

Checked both ways, because if it did, `gpui-shell` might have been
reachable without a migration. It is not:

- **Our tree:** `Cargo.lock` contains zero `gpui-kit`,
  `gpui-component`, `gpui-shell`, or `gpui-base` packages. The GPUI
  in the graph is `bezel-gpui 0.4.1+gpui.cb5490` (plus
  `bezel-gpui-platform`, `bezel-gpui-shared-string`), named in the
  workspace `Cargo.toml` as "our zed fork, published from
  crabtalk/zed". Every vendored crate in `crates/*/Cargo.toml`
  depends on that same workspace `gpui` and nothing from Longbridge.
- **Upstream:** Bezel is crabtalk's component library
  (github.com/crabtalk/bezel). Its README's install section says an
  app names `gpui = { package = "bezel-gpui" }` and
  `gpui_platform = { package = "bezel-gpui-platform" }` because
  "both are our fork of gpui, published under `bezel-gpui*`", and
  warns that every gpui type path goes through `bezel::gpui` "so a
  second gpui cannot creep into the graph". crates.io describes
  `bezel-gpui` as "a modified distribution of `gpui` from
  zed-industries/zed … modifications at crabtalk/zed". No gpui-kit
  dependency anywhere upstream either.

So Bezel and GPUI Kit are two independent component libraries on
two different GPUI forks (crabtalk's `bezel-gpui` 0.4.1 vs official
`gpui` 0.3). Their types are not interchangeable: a `gpui-shell`
panel cannot be mounted in a Bezel window.

## Audit: what already exists

The plugin MVP was already built (Waves 6/12), not a stub:

- **Host** (`app/src/plugins.rs`, ~3.1k lines): one `rquickjs`
  0.15 runtime per plugin, 32 MiB memory / 512 KiB stack caps,
  interrupt-handler deadlines (load 2 s, calls 1 s), error
  isolation (a throwing plugin is a listed failure, never a
  crash), microtask pump so async `onload` works.
- **Loading:** `<vault>/.mindvault/plugins/<id>/manifest.json` +
  `main.js`, strict validation (slug id = folder name, version
  shape, size caps, unknown permissions are an error, `main` is a
  plain file name). Invalid plugins are listed with their error.
- **Capability model:** declared ∩ granted, enforced at call time;
  disabled by default; enabling auto-grants declared permissions
  except `network` and `secrets`; safe mode stops all plugin code;
  every grant individually revocable, effective immediately
  (toggle → persist → host reload, no restart).
- **API:** `notice`, `vault.listNotes/readNote/writeNote/
  createNote/appendNote` (vault-contained, symlink-checked),
  `workspace.activeNote`, `commands.register`, `ribbon.add`,
  `settings.register/get/set` (host-rendered), markdown
  post-processors + fence handlers (text in, text out; note JS is
  never evaluated), `secrets.*` in the OS keychain, `console.*`.
- **Obsidian shim** (`app/src/obsidian_shim.js`): bundles that
  `require("obsidian")` run against a mapped subset — Plugin,
  Notice, ribbon, commands, setting tabs, code-block processors,
  loadData/saveData, vault reads/writes. Unsupported surface
  throws a named error or logs; never a silent fake.
- **Registry/install** (`app/src/plugin_registry.rs`): registry
  index fetch, zip/folder/URL install with containment + CRC +
  caps, update with grant intersection, uninstall with secret
  cleanup. Installing never runs code.
- **Example + docs:** `app/examples/plugins/word-count`,
  `docs/plugins.md`, `context/plugin-api.md`.

Gaps found by the audit (closed in this branch):

1. No editor API — a plugin could not insert at the cursor or
   replace the selection, and Obsidian `editorCallback` /
   `checkCallback` commands were skipped by the shim. That is the
   single most common shape of real Obsidian plugin.
2. No consolidated author-facing API reference (`docs/plugins.md`
   was an overview pointing at the design doc).
3. Live enable/disable, palette, ribbon, and settings rendering
   needed end-to-end verification, not just code reading.

## gpui-shell, honestly

`gpui-shell` (Longbridge, part of GPUI Kit) is the reference design
for exactly this feature: a Rust GPUI host loads JS plugins in
QuickJS (rquickjs), zero capabilities by default, host grants what
a script may reach, scripts describe UI and Rust renders it, hot
reload, generated `.d.ts`. Measured cost ~+13.5 MiB binary /
+14 MiB memory. It is also, by its own docs, **Preview**: not yet
on crates.io, API expected to change, and "plugin hosting inside
existing apps is only partly finished" — the standalone JS-app
path is what works end to end today. It is built on `gpui-base`
and official `gpui` 0.3.

## Options

| Option | What it means | Cost | Risk |
|---|---|---|---|
| (a) Migrate to official gpui + GPUI Kit, adopt gpui-shell | Rewrite/port the vendored Bezel stack (~140k lines) and every app surface onto a different GPUI fork + component library, then bet the plugin API on a Preview crate whose embed-in-existing-app path is unfinished | Weeks; effectively a second app | Highest: two moving targets, feature regressions across the whole UI, plugin API hostage to an unstable interface |
| (b) Port gpui-shell's declarative-panel idea onto Bezel | Keep Bezel + own host; add a declarative element-tree protocol so plugins can describe panels the host renders with Bezel components | ~5–10k lines, 1–2 weeks | Medium: a real protocol to design/version; only worth it when plugins actually demand panels |
| (c) Own host on the existing rquickjs sandbox (chosen) | Finish the gaps in the host that already ships: editor API, shim editor commands, docs, verification. Registrations stay data the host renders, so the API is renderer-agnostic | ~300–600 lines, 0.5–1 day | Lowest: no new dependency, no migration, capability model already proven |

## Recommendation

**Option (c), done in this branch.** The host already embodies the
gpui-shell pattern that matters (QuickJS + host-controlled
capability grants + declarative registrations) without the
migration or the Preview dependency. What was missing was the
editor surface, not the architecture.

Revisit (b) only on demonstrated demand for plugin panels — and
then as a declarative protocol over Bezel, still not a migration.
Revisit (a) only if Bezel stalls or official GPUI gains something
load-bearing that cannot be ported; that is its own spike with a
compile-against-Kit branch measuring real breakage, not a leap.
Because plugin registrations are data, either future re-skins the
host rather than redefining the plugin API.

## What this branch added

- `editor-write` permission + `mindvault.editor.*`
  (`getSelection`/`getValue`/`getCursor` under `read-notes`;
  `insertAtCursor`/`replaceSelection`/`setCursor`/`setSelection`
  under `editor-write`). Edits apply to the live buffer as one
  undo step; a throwing command applies nothing.
- Shim: `editorCallback`, `editorCheckCallback`, and
  `checkCallback` commands register and run; an Obsidian `Editor`
  object (`getValue`, `getSelection`, `replaceSelection`,
  `getCursor`, `setCursor`, `setSelection`, `getLine`,
  `lineCount`, `lastLine`, `getRange`, `replaceRange`),
  `MarkdownView`, `workspace.getActiveViewOfType(MarkdownView)`,
  `workspace.activeEditor`. Obsidian manifests now also declare
  `editor-write` in the synthesized permission set, shown in
  Settings before enabling like every other grant.
- Example plugin: "Insert word count at cursor" command.
- `docs/plugin-api.md`: consolidated API reference.
- Verification: host tests for editor permission/denial, insert
  vs replace semantics, throw-atomicity, shim editor commands;
  screenshots of Settings (enabled + settings rendered), palette
  entry, ribbon, and the sample plugin's editor effect.

Known limitations, stated plainly:

- Editor value is the note **body**; frontmatter is excluded, so
  plugin edits cannot rewrite properties (and Obsidian
  `editor.getValue()` therefore omits frontmatter here).
- `checkCallback` cannot gate palette visibility; it runs with
  `checking=false` when the command is invoked.
- No plugin panels/DOM, timers, events, network, or clipboard —
  same v1 boundary as before; panels are option (b) if demanded.
- No hot reload; Rescan/re-enable reloads (explicit, by design).
