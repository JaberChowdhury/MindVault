# User themes and CSS snippets

MindVault has three theme layers, bottom to top:

1. **Bundled families** (Settings → Appearance → Themes): MindVault Default
   (Dark/Light, each also Glass, plus a Black dark variant), Coral, and the
   Bezel families. Saved configs naming the default family by its pre-rename
   name migrate automatically on load, palette unchanged.
2. **Custom-theme editor**: tint/accent sliders, exact accent/background/text
   colours, radius, interface font size, line width. Saved themes live in the
   global state file.
3. **User theme files + CSS snippets** (this document): files on disk, watched
   and live-reloaded.

## Where files live

| Kind     | Vault (wins name collisions)      | Global (all vaults)                    |
|----------|-----------------------------------|----------------------------------------|
| Themes   | `<vault>/.mindvault/themes/*.json`   | `~/.config/mindvault/themes/*.json`    |
| Snippets | `<vault>/.mindvault/snippets/*.css`  | `~/.config/mindvault/snippets/*.css`   |

A vault file shadows a global file of the same name (the global one is listed
as *shadowed* and cannot be enabled until the vault copy is removed). Files
are capped at 256 KiB and 128 per folder/scope; a broken theme file shows as
an error row in the browser instead of failing the load.

Settings → Appearance has the browser: preview swatches built from each theme
itself, **Install from file…** (validates, copies into the vault themes folder
— global when no vault is open — and enables), **Enable**, **Disable file
theme**, folder buttons, and **Reload**. Snippets have per-file toggles that
persist immediately. Editing an enabled theme/snippet file on disk reloads it
live (debounced watcher); creating the folders after launch works via the
folder buttons or Reload, which restart the watcher.

## Theme file format

One JSON object. It is the custom-theme editor's export format plus optional
metadata and a `tokens` map, so **Export JSON…** output installs as-is:

```json
{
  "name": "Midnight Violet",
  "author": "MD",
  "version": "1.2",
  "description": "Violet accent on a slate-tinted dark base.",
  "base_theme": "MindVault Default Dark",
  "glass_opacity": 65,
  "radius": 12,
  "font_size": 14,
  "line_width": 820,
  "tint_hue": 257.4, "tint_chroma": 0.046,
  "accent_hue": 276.9, "accent_chroma": 0.182,
  "accent_color": "#a78bfa",
  "background_color": "#17141f",
  "text_color": "#ece7f5",
  "tokens": {
    "surface": "#1e1a2b",
    "border": "#3b3355",
    "syntax.keyword": "#c4b5fd"
  }
}
```

Every field is optional except that a name must come from `name` or the file
name. Unknown fields are ignored; out-of-range numbers are clamped to the
editor's slider ranges; unparseable colours are dropped with a warning shown
in the browser.

Enabling a theme copies its overrides into the live custom theme, pins
`base_theme` (a bundled family name; unknown names keep the current family
and warn) and `glass_opacity`, and layers `tokens` over the built palette.
Moving any editor slider afterwards leaves the file theme (the overrides
become ordinary custom values; the token layer drops). Picking a bundled
family card does the same. **Disable file theme** keeps the overrides and
drops only the tokens.

`tokens` keys are Bezel theme token names: `bg`, `surface`, `surface_raised`,
`surface_card`, `surface_dialog`, `surface_overlay`, `surface_raised_hover`,
`element_hover`, `element_active`, `border_faint`, `border`, `border_strong`,
`canvas_grid`, `text`, `text_muted`, `text_faint`, `text_dim`, `solid`,
`on_solid`, `accent`, `accent_strong`, `on_accent`, `danger`, `danger_muted`,
`danger_strong`, `warning`, `warning_muted`, `success`, `success_muted`,
`busy`, `band`, `input_bg`, `selection`, `cursor`, `caret`, `ring`,
`drop_line`, `drop_target`, `code_text`, `code_wash`, `diff_add`, `diff_del`,
`diff_hunk_bg`, `vibrancy_tone`, `content_background`, `syntax.*` (comment,
keyword, string, string_special, escape, number, boolean, type_name,
type_builtin, constructor, function, function_builtin, macro_name, property,
constant, variable, variable_special, parameter, operator, punctuation, tag,
attribute, label, invalid), `terminal.bg`, and `terminal.ansi.*` (black, red,
green, yellow, blue, magenta, cyan, white, and the `bright_*` set). Values are
CSS colours in the subset below.

Token derivations, unless the derived token is also set: `bg` also sets
`content_background` (the glass editor fill), `surface` also sets
`vibrancy_tone` (the glass chrome tint), `accent` also sets `ring` and
`caret`, `text` also sets `code_text`. Tokens land after glass finalisation,
so they are the exact colours painted; glass plate alphas do not re-derive
from an overridden `bg`. The focus ring is still pushed to ≥3:1 contrast
against the background/dialog — an accent may be invisible, the ring may not.

`text`, `text_muted`, and `text_faint` are ink alphas over the text colour in
Bezel's model: an explicit token contributes its exact alpha, and the hue
follows `text`. A differently-hued muted colour is therefore not expressible;
set `text` and the muted/faint alphas instead.

## CSS snippets: the supported subset

MindVault is GPUI, not a web view, so snippets are a documented subset mapped
onto theme tokens — not a CSS engine. Enabled snippets apply after the active
theme, in alphabetical order by file name (later wins per token). Anything
outside the subset is collected as a per-snippet warning in Settings (the
supported pieces still apply), never silently dropped.

### Variables (on `:root`, `body`, `.mindvault`, `.theme-dark`, `.theme-light`)

Obsidian-style names map to tokens, including `--background-primary` (bg),
`--background-primary-alt`, `--background-secondary` (surface),
`--background-secondary-alt`, `--background-modifier-border` /
`-border-hover` / `-hover` / `-active-hover` / `-form-field` / `-error` /
`-success`, `--text-normal`, `--text-muted`, `--text-faint`, `--text-accent`,
`--text-accent-hover`, `--text-on-accent`, `--text-error`, `--text-success`,
`--text-warning`, `--text-selection`, `--interactive-normal` / `-hover` /
`-accent` / `-accent-hover`, `--color-accent`, `--color-red`, `--color-green`,
`--color-yellow`, `--color-orange`, `--caret-color`, `--code-background`,
`--code-normal`, `--titlebar-background`, `--ribbon-background`,
`--tab-background-active`, `--divider-color`, `--modal-background`,
`--popover-background`, `--input-background`, `--button-background`.

Every token is also reachable directly as `--mv-<token>` with hyphens for
underscores/dots: `--mv-surface-raised`, `--mv-syntax-keyword`,
`--mv-terminal-ansi-bright-red`, `--mv-terminal-bg`, …

Numeric/font knobs: `--radius` (also `--radius-s/m/l`), `--font-text-size`
(also `--font-size`), `--file-line-width` (also `--line-width`),
`--mv-glass-opacity` (0–100), `--font-interface` / `--font-text` /
`--font-ui`, `--font-monospace`. A snippet knob wins over the corresponding
Settings value while the snippet is enabled; values clamp to the editor
ranges (radius 0–16px, font 11–18, line width 520–1000px).

`.theme-dark { … }` / `.theme-light { … }` rules apply only in that
appearance. `var(--x)` and `var(--x, fallback)` resolve against variables
defined in the same snippet (root rules); cycles and unknown variables warn.

### Selectors and properties

`background`/`background-color`, `color`, and `border-color` on: `body`,
`.workspace`, `.app`, `.window`, `.mindvault` (bg/text/border); `.sidebar`,
`.workspace-sidedock`, `.nav-files-container`, `.titlebar`,
`.workspace-ribbon`, `.status-bar`, `.tab`, `.workspace-tab-header`,
`.tab.active`, `.workspace-tab-header.is-active` (surface family);
`.editor`, `.markdown-source-view`, `.markdown-reading-view`, `.cm-editor`,
`.workspace-leaf-content` (content background/text); `.modal`, `.dialog`,
`.prompt` (dialog surface); `.popover`, `.menu`, `.suggestion-container`
(overlay surface); `input`, `textarea`, `select`, `.input`; `button`,
`.button`, `.mod-cta`; `a`, `.link`, `.internal-link`, `.external-link`
(colour = accent); `code`, `.cm-inline-code`; `::selection`, `.selection`;
`.caret`, `.cm-cursor`. Plus `caret-color` and `outline-color` (ring)
anywhere, `font-size` on root/editor selectors, `border-radius` on root
selectors, `max-width` on editor selectors (line width), and `font-family`
on root/editor/code selectors.

### Colours

`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`/`rgba()` (integers or
percentages, comma or space syntax, optional `/ alpha`), `hsl()`/`hsla()`,
and a small named set (black, white, transparent, red, green, blue, yellow,
orange, purple, pink, gray/grey). `!important` is accepted and ignored
(snippet order is the cascade).

### Not supported (warns, does not apply)

`@media`, `@import`, and other at-rules; layout properties (`display`,
`margin`, `padding`, `transform`, … — GPUI layout is not CSS); gradients and
background images; pseudo-classes/elements other than `::selection`;
descendant/child/attribute selectors; variables defined on non-root
selectors; per-element radii/font sizes beyond the global knobs above;
scrollbar styling; animations/transitions. An Obsidian snippet will usually
apply its variable overrides and warn about the rest — check the warnings
under the snippet in Settings.

## Honest scope

- No theme marketplace / install-from-repo: install is from a local file or
  by dropping files into the folders (sync them with git if you like — they
  are plain files in the vault).
- No Obsidian `theme.css` compatibility: an Obsidian theme's variables can be
  pasted into a snippet and mostly map, but its selectors/layout rules warn.
  Convert a theme by moving its variables into a snippet or its colours into
  a theme file's `tokens`.
- Snippets cannot restyle individual widgets beyond the token/selector table
  above; there is no DOM to target.
- The active file theme and enabled snippets are global settings (they follow
  you across vaults); a vault theme enabled in one vault simply shows as
  unavailable in another vault that lacks the file, keeping its copied
  overrides.
