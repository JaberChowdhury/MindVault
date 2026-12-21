# Font settings & zoom

Settings → Appearance → Fonts. Every control applies live and is
saved immediately to the global state file
(`~/.config/mindvault/state.json`, under `fonts`), so choices
survive restart and apply in every vault.

## The three slots

| Slot | Surface | Default |
| --- | --- | --- |
| Editor font | Source mode — the markdown text itself | System face, 16pt |
| Reading font | Live preview — the document as it reads (embeds and other read-only renders follow) | Theme body face, 16pt |
| Monospace font | Inline code, code fences, terminal, diffs | Platform monospace, 14pt |

Each slot has a family picker and a size slider (editor/reading
10–32pt, monospace 8–28pt). The picker lists the bundled faces
(Geist, Geist Mono) first, then every installed system family,
filterable, each row previewed in its own face; "System default"
clears a slot back to the theme/platform face. The sample under
each slot is set in the chosen family at its effective size.

Installs from before font settings existed keep the document size
their custom-theme font size gave them (that slider is now
"Interface font size" and sizes the chrome only); the 16/16/14
defaults above are for fresh installs.

## Zoom

`Ctrl/Cmd +` / `Ctrl/Cmd -` step the document zoom by one point,
`Ctrl/Cmd+0` returns to the configured sizes. Zoom is an
adjustment over the configured sizes, not a rewrite of them, and
it is persisted with the font settings. The same actions are the
Zoom in / Zoom out / Reset zoom commands (command palette,
rebindable in Settings → Hotkeys), the stepper in Settings →
Appearance → Fonts, and — while zoomed — a percentage in the
status bar that resets on click. Code scales in proportion to
the prose, so its ratio holds at any zoom.
