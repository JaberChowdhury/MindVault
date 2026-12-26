# Word Count (example MindVault plugin)

The reference plugin for host v1. Install it from
**Settings → Plugins → Install example plugin**, then enable it
(plugins are disabled by default; enabling grants the declared
permissions except `network`, which this plugin does not declare).

It demonstrates the v1 surface:

- three palette commands (`commands` permission), one of which
  inserts the count at the cursor (`editor-write` — the edit lands
  in the live buffer as one undo step),
- a ribbon button (`ribbon`),
- a text and a toggle setting rendered by the host (`settings`),
- reading the active note and the vault (`read-notes`),
- a ` ```wordcount ` fence handler and a markdown post-processor,
- `mindvault.notice()` and `console.log()` (no permission needed).

To write your own: copy this folder to
`<vault>/.mindvault/plugins/<your-id>/`, edit `manifest.json`
(the `id` must match the folder name) and `main.js`, then
**Settings → Plugins → Rescan**. The full API and capability model
are in `docs/plugin-api.md` in the MindVault repo.
