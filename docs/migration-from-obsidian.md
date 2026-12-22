# Migrating from Obsidian

Your notes are plain markdown in a folder, so they already work:
open the vault folder in MindVault and everything — wikilinks,
canvas files, bases, drawings, daily notes — is read in place.
Nothing is converted and your `.obsidian/` folder is left exactly
as it is, so going back is always possible.

## Importing your configuration

**Settings → Migration → Choose Obsidian vault…** reads the
vault's `.obsidian/` folder and shows a dry-run report before
changing anything:

- **Mapped** — settings, hotkeys, core-plugin toggles,
  daily/template configuration and bookmarks that have a direct
  MindVault equivalent.
- **Partial** — things that carry over with a difference (for
  example Obsidian's two auto-pair switches becoming one), with
  the difference spelled out.
- **Not imported** — community themes and CSS snippets (CSS for
  Obsidian's interface; MindVault is native), workspace layouts,
  and anything else without an equivalent. Every file in
  `.obsidian/` is listed by name, so nothing is silently dropped.

**Apply import** writes the mapped settings through immediately.
Hotkeys arrive as a named profile (e.g. “Obsidian (My Vault)”);
your previous bindings are saved as a profile first, so switching
back is one click in the same tab. **Save report…** writes the
report as markdown you can keep or share.

## Hotkey profiles

Settings → Migration also manages named binding sets: save the
current bindings under a name, switch between profiles (edits are
saved back into the profile you leave), delete, and export a
profile as MindVault JSON or as Obsidian's `hotkeys.json` for
going the other way. A profile file in either format can be
imported back.

## Community plugins

The report inventories the plugins installed in the Obsidian
vault and classifies each one:

- **Built in** — Dataview, Templater, Calendar, Kanban, Tasks,
  Excalidraw, Linter, Commander, Git and friends are native
  MindVault features; your existing notes, boards, drawings and
  templates keep working without the plugin.
- **Shim candidate** — small plugins that only add commands,
  ribbon buttons, notices, code-block processors or saved data
  can run through MindVault's compatibility shim. Copy the plugin
  folder into `<vault>/.mindvault/plugins/`, rescan in
  Settings → Plugins, review the permissions it will get, and
  enable it. It starts disabled like every plugin.
- **Not compatible** — plugins that need Obsidian's DOM, custom
  views, CodeMirror editor extensions, Electron/Node, or network
  access cannot run in MindVault's sandbox. The report names the
  blocker for each one.

The import never copies or enables a plugin for you.

## Step by step

1. **Back up the vault folder** (you should anyway; MindVault does not
   convert anything, but a copy costs nothing).
2. **Install MindVault** — see the [user guide](user-guide.md#install).
   No account to create, nothing to sign into.
3. **Open the vault folder** in MindVault. Notes, attachments, canvas
   files, bases, drawings, and daily notes are read in place. Your
   `.obsidian/` folder is left untouched, so Obsidian still opens the
   same vault exactly as before.
4. **Import your configuration** (optional): Settings → Migration →
   Choose Obsidian vault…, review the dry-run report, then Apply.
5. **Check your plugins** against the report's classification (below).
   The big ones — Dataview, Templater, Calendar, Kanban, Tasks,
   Excalidraw, Git, Linter, Commander — are built in, so their notes,
   boards, drawings, and templates already work.
6. **Keep syncing however you already do** (git, Syncthing, iCloud,
   Dropbox…): the vault is still a plain folder. MindVault's file
   watcher picks up external changes and prompts on conflicts instead
   of overwriting.

## What carries over

| In Obsidian | In MindVault |
| --- | --- |
| Notes, wikilinks, embeds, tags, properties | Same files, same syntax |
| `.canvas` boards, `.base` views, `.excalidraw.md` drawings | Same open formats, edited in-app |
| Daily/periodic notes, templates | Same folders; Templater syntax supported |
| Dataview queries, Tasks, Kanban boards | Built in, same markdown |
| Settings, hotkeys, bookmarks | Imported via Settings → Migration (dry-run first) |
| Community themes / CSS snippets | Not imported — pick a built-in theme or write a [theme file](themes.md) |
| Workspace layouts | Not imported — recreate as MindVault workspaces |
| Community plugins | Classified per plugin (built-in / shim / incompatible) |
| Obsidian Sync / Publish | Not needed for the app; use any folder sync, and [static publish](publish-uri.md) for sites |

Keyboard defaults match Obsidian's where Obsidian has one — see the
[shortcut reference](keyboard-shortcuts.md) for the few deliberate
differences.

## Going back

There is nothing to undo: delete `<vault>/.mindvault/` if you want the
folder pristine, and open the vault in Obsidian (or any markdown tool)
as before. Hotkey profiles can also be exported back to Obsidian's
`hotkeys.json` from Settings → Migration. Open formats are the point:
**no account, no subscription, no lock-in — in either direction.**
