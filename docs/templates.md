# Templates and dynamic templates

Templates are markdown files in the templates folder (default
`Templates/` in the vault; change it in Settings → Templates).
Insert one into the current note or create a new note from it via
the ribbon, the editor menu, or the command palette ("Insert
template" / "Create new note from template"). Periodic notes
(daily/weekly/…) can name a template in Settings → Templates; it is
expanded when the period note is first created.

Two syntaxes may be mixed in one template:

## Core variables

- `{{title}}` — destination note title
- `{{date}}`, `{{date:FORMAT}}`, `{{time}}`, `{{time:FORMAT}}` —
  moment-style formats (`YYYY-MM-DD`, `dddd, MMMM Do`, …)
- `{{cursor}}` — where the caret lands after insertion/creation

## Dynamic blocks (`<% tp.* %>`)

A clean-room, format-compatible subset of the syntax popularised by
Obsidian's Templater plugin (no Templater code is reused). Supported:

- `tp.file.title`, `tp.file.path`, `tp.file.folder`, `tp.file.name`,
  `tp.file.extension`, `tp.file.tags`, `tp.file.content`,
  `tp.file.selection()`, `tp.file.creation_date(format?)`,
  `tp.file.last_modified_date(format?)`, `tp.file.cursor(order?)`
- `tp.date.now(format?, offset?, reference?, reference_format?)`,
  `tp.date.yesterday(format?)`, `tp.date.tomorrow(format?)`,
  `tp.date.weekday(format?, weekday?)` (0 = Sunday). Formats are
  moment-style. `tp.file.now` / `tp.file.date` alias `tp.date.now`.
- `tp.frontmatter.<key>` — the target note's properties (for a note
  being created, the template's own frontmatter)
- `tp.system.prompt(label?, default?, throw_on_cancel?)` and
  `tp.system.suggester(text_items, items?, throw_on_cancel?,
  placeholder?)` — answered in a dialog, one question at a time.
  Cancel answers `null` (or fails the template when
  `throw_on_cancel` is true); Esc abandons the template entirely —
  nothing is inserted or created (a periodic note still opens as a
  plain note). `await` before a prompt is accepted.
- Expression blocks `<% expr %>`: literals, arrays/objects,
  template literals (`` `hi ${name}` ``), ternary, logic,
  comparisons, arithmetic, indexing, and common string/array
  methods (`toUpperCase`, `trim`, `includes`, `split`, `join`,
  `map(x => …)`, `filter`, …).
- Execution blocks `<%* … %>` over a safe statement subset:
  `const`/`let`/`var`, assignment and `+=` (including to `tR`, the
  result-so-far string), `if`/`else`, `for (const x of list)`.
- Whitespace trimming `<%- … -%>` and dynamic blocks `<%+ … %>`.

Not supported — each fails with an error naming it rather than
inserting blanks: `tp.user.*` scripts, `tp.web.*`, `tp.obsidian.*`,
file mutation (`tp.file.create_new`, `move`, `rename`, `delete`),
`tp.system.clipboard`, regex literals, classes, `while` loops, and
arbitrary JavaScript.

## System commands

`tp.system.command("…")` runs a shell command, so it is **off by
default**. Enable "Allow system commands in templates" in
Settings → Templates to allow it for that vault only. Dynamic
templates otherwise have no host access: no filesystem, no network,
no arbitrary code execution.
