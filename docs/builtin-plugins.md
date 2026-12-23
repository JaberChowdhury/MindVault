# Built-in plugins

Every option on the left ribbon — and every other built-in feature
module — is a **built-in plugin** described in one registry:
`app/src/builtin_plugins.rs` (`BUILTIN_PLUGINS`). The ribbon, command
gating, Settings → Core plugins, settings search and per-vault
persistence all read that table, so a new feature becomes a plugin by
adding one entry, not by wiring five surfaces.

## What a plugin entry declares

| Field | Meaning |
|---|---|
| `id` | Stable kebab-case id. Persisted — never rename a shipped id. |
| `name`, `description` | Shown in Settings → Core plugins and search. |
| `icon` | Lucide glyph (`ui::icons::glyph::*`), used in the list and page. |
| `commands` | Every command id the plugin owns. A command belongs to exactly one plugin (pinned by test). |
| `ribbon` | Optional ribbon button: element id + the command it runs. |
| `default_enabled` | On unless the user turns it off. |
| `essential` | Cannot be turned off (Settings, Help, vault switcher — the way back in). |
| `tab` | Optional dedicated Settings tab the plugin page links to. |
| `settings` | The plugin's own settings rows (schema below). |

## What turning a plugin off does

- Its ribbon button disappears.
- Its commands leave the palette and refuse from hotkeys, ribbon pins
  and macros with a notice naming the switch
  (`NotesApp::disabled_core_plugin_for`, checked in `run_command`).
- Whatever it had open closes gracefully: its sidebar view falls back
  to Files/Outline, graph/canvas/drawing/statistics surfaces close
  (`close_plugin_surfaces` in `app/src/app/settings_panes.rs`).
- Nothing is deleted. Turning it back on restores it exactly.

Choices persist **per vault** in `<vault>/.mindvault/state.json`
(`core_disabled`, `plugin_settings`). Vaults from before per-vault
plugins seed from the legacy global list on first open. Git and Page
preview also drive their long-standing dedicated toggles, so the two
surfaces can never disagree.

## The plugin's settings page

Settings → Core plugins lists every plugin with its icon and on/off
toggle; the gear opens its own page with:

- **Enabled** (or "Always on" for essential plugins),
- **Show in ribbon** for ribbon plugins — hide the button, keep the
  commands,
- the plugin's schema rows,
- its exact settings section, embedded in the page — Git embeds the
  Git integration + Sync section (its gear used to land on General),
  Linter/Canvas/Templates/AI embed their tabs, Drawings embeds its
  folder row, Command palette links to Hotkeys (its own tab). A gear
  never lands on a shared tab's top.
- its commands with their current chords.

Settings search finds each plugin and each schema row, and jumps
straight to the page.

### Settings schema

Each `PluginSetting { key, title, description, binding }` is a toggle
row. `binding` names an existing `SettingsState` field, dispatched in
`NotesApp::plugin_setting` / `toggle_plugin_setting`
(`app/src/app/settings_panes.rs`) — add the field there if you add a
row, so the plugin page and any older tab share one truth. Do not add
rows that do nothing.

## Adding a new built-in plugin

1. Add its command(s) to `app/src/commands.rs` and dispatch in
   `app/src/app/commands_pane.rs` (gating is automatic once the
   command is listed in the registry).
2. Add one entry to `BUILTIN_PLUGINS` — ribbon order first, then
   non-ribbon modules; the Settings list shows registry order.
3. If it has a ribbon button, paint it in `ribbon()` in
   `app/src/app/paint.rs` with the registered element id and pass its
   command to `item(...)` so off/hidden hides it. Add the element id
   to `every_ribbon_button_is_a_plugin` in the registry tests.
4. If it owns a pane/surface, add its close case to
   `close_plugin_surfaces`.
5. Add schema rows for its real tweaks (above).
6. Verify: `cargo test -p markdown-editor builtin_plugins settings`,
   clippy, and screenshots — `SHOT_SETTINGS=core-plugins`,
   `SHOT_PLUGIN_PAGE=<id>`, `SHOT_PLUGINS_OFF=<id>` (ribbon without it).

Community (QuickJS) plugins are a separate system — see
`docs/plugins.md` and `context/plugin-api.md`. Built-in plugins are
compiled in; they are not installable or removable, only switchable.
