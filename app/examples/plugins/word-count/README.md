# Word Count (example MindVault plugin)

The reference plugin for host v1. Install it from
**Settings → Plugins → Install example plugin**, then enable it
(plugins are disabled by default; enabling grants the declared
permissions except `network`, which this plugin does not declare).

It demonstrates the whole v1 surface that needs no write access:

- two palette commands (`commands` permission),
- a ribbon button (`ribbon`),
- a text and a toggle setting rendered by the host (`settings`),
- reading the active note and the vault (`read-notes`),
- a ` ```wordcount ` fence handler and a markdown post-processor,
- `mindvault.notice()` and `console.log()` (no permission needed).

To write your own: copy this folder to
`<vault>/.mindvault/plugins/<your-id>/`, edit `manifest.json`
(the `id` must match the folder name) and `main.js`, then
**Settings → Plugins → Rescan**. The full API and capability model
are in `context/plugin-api.md` in the MindVault repo.
