# MindVault plugins

Plugins are small JavaScript programs that live inside a vault and
run sandboxed, with only the permissions you grant them.

## Installing and enabling

A plugin is a folder in your vault:

```
<vault>/.mindvault/plugins/<plugin-id>/
  manifest.json
  main.js
```

Copy a plugin folder there, then open **Settings → Plugins** and
**Rescan**. New plugins are **disabled by default** — nothing runs
until you enable a plugin. Enabling grants the permissions it
declared in its manifest, **except network**, which always needs
its own toggle (and currently enables nothing: plugin host v1 has
no network API). Every permission can be revoked individually;
revoking takes effect immediately.

**Safe mode** (top of Settings → Plugins) stops all plugin code in
the vault, whatever is enabled. Use it to bisect a misbehaving
plugin.

Try it: **Settings → Plugins → Install example plugin** copies the
bundled Word Count example into your vault. Enable it, then run
“Word Count: Count words in active note” from the command palette
or its ribbon button.

## What plugins can and cannot do

A plugin runs in its own QuickJS sandbox. There is no filesystem,
network, `require`, or `fetch` inside it — the only bridge out is
the `mindvault` API, and each call checks the permissions you
granted:

| Permission | Allows |
|---|---|
| `read-notes` | List/read notes, read the active note |
| `write-notes` | Create/overwrite/append notes (inside the vault only) |
| `editor-write` | Insert at the cursor / replace the selection in the active editor (one undo step) |
| `commands` | Palette commands, markdown post-processors, fence handlers |
| `ribbon` | Ribbon buttons |
| `settings` | Its own settings, stored in the vault |
| `network` | Reserved; no API in v1, never auto-granted |
| `secrets` | Its own secrets in the OS keychain; never auto-granted |

JavaScript written inside notes is never executed.

## Secrets

A plugin with the `secrets` permission can store API keys and
tokens with `mindvault.secrets.set("api-key", value)` /
`get` / `delete` / `has`. Values live in your operating system's
keychain (macOS Keychain, Windows Credential Manager, Linux
Secret Service), namespaced to that plugin and vault — never in
the vault itself. If no OS keychain is available, secret calls
fail rather than falling back to a file. Settings → Plugins shows
keychain availability and the names (never values) of stored
secrets, with per-secret deletion.

## Writing a plugin

`manifest.json`:

```json
{
  "id": "my-plugin",
  "name": "My Plugin",
  "version": "1.0.0",
  "description": "What it does.",
  "permissions": ["read-notes", "commands"]
}
```

The `id` must match the folder name. `main.js` runs at load;
register things in `onload`:

```js
function onload() {
  mindvault.commands.register({
    id: "hello",
    title: "Say hello",
    callback: function () {
      const note = mindvault.workspace.activeNote();
      mindvault.notice(note ? "Hello from " + note.title : "Open a note first");
    },
  });
}
```

Full API reference (`vault`, `workspace`, `editor`, `commands`,
`ribbon`, `settings`, `markdown` post-processors and fence
handlers, `secrets`, `notice`, `console.log`, and the Obsidian
compatibility shim): `docs/plugin-api.md`. Design rationale:
`context/plugin-api.md` and `context/plugin-system-spike.md` in
the MindVault repo. The example plugin in
`app/examples/plugins/word-count/` exercises the whole surface,
including inserting its count at the cursor.
