# The `.todo` board format

A `.todo` file is one kanban-style board, stored as **plain UTF-8 JSON** —
pretty-printed (two-space indent), default-valued fields omitted, one
trailing newline. It is a normal vault file: it diffs, merges, greps and
syncs like a note, any text editor can open it, and `mindvault todo …`
inspects/edits it from the shell. The model and parser live in
`app/src/todo_format.rs`, the v2 pure logic (swimlanes, recurrence,
dependencies, automation, templates, importers) in
`app/src/todo_v2.rs`; this document is the spec they implement.
Visual/numeric design specs for rendering a board are in
[todo-design.md](todo-design.md).

**"v2" is a feature wave, not a schema bump.** Every v2 field below is
additive, optional and omitted at its default, so `version` stays `1`:
a v1 file opens unchanged with no migration, and an older build
opening a v2 file preserves the fields it does not know (see
[Compatibility rules](#compatibility-rules)).

## Why plain JSON, not compression

Compression by default was considered and measured. A synthetic but
realistic 1000-card board (4 columns; every card has a 5-word title, a
markdown description with an 18-word paragraph and a 2-item checklist,
priority, due date and 2 labels — far bigger than a real board) encodes as:

| Encoding | Size | vs pretty JSON |
| --- | ---: | ---: |
| Pretty JSON (what we write) | 609,435 B | 100% |
| Minified JSON | 492,299 B | 81% |
| gzip of the pretty JSON | 81,234 B | 13% |
| gzip + base64 JSON envelope | ~108,376 B | 18% |
| zlib of pretty JSON (≈ a git loose object) | 81,222 B | 13% |

Measured by the reproducible `thousand_card_size_benchmark` test in
`todo_format.rs` (deterministic seed, prints on every run; parsing the
609 KB board took ~26 ms in a debug build).

Gzip is ~7.5× smaller on disk, and we still don't use it, because the
savings are mostly illusory where boards actually live:

- **Git already compresses it.** A 609 KB board is an ~81 KB git object —
  the same as gzip — and delta packing makes each subsequent edit cost
  roughly the size of the change. A pre-compressed blob defeats delta
  packing: changing one card title rewrites the whole ~81 KB blob, so a
  board edited daily grows repo history *faster* compressed than plain.
- **Typical boards are tiny.** 20 cards ≈ 12 KB pretty JSON; 100 cards
  ≈ 61 KB. The 1000-card case is a stress bound, not a workload.
- **Diffs, merges, grep, search indexing and hand repair** all work on
  text. A merge conflict in JSON is resolvable line by line; in a gzip
  blob it is "pick one whole board and lose the other side's edits".
- **Corruption blast radius.** A flipped byte in JSON damages one field
  and the rest is recoverable by hand; in gzip it can lose the board.
- **External editability** (scripts, other tools, future importers) needs
  no decompression step and no MindVault binary.

Escape hatch, so this is reversible: `TodoBoard::parse` **accepts** a gzip
container (magic bytes `1f 8b`) holding the same JSON, `to_bytes_gzip()`
produces one, and `mindvault todo export <file>` always emits plain JSON
(`--md` for markdown). If a future board size ever justifies compression,
flipping the writer breaks nothing that reads through `parse`.

Minified JSON was also rejected: it saves only 20% while making every
diff a single line.

## File layout

```json
{
  "version": 1,
  "title": "Release",
  "columns": [
    { "id": "col-m3k9x2-1a2b3c", "title": "Todo" },
    { "id": "col-m3k9x2-4d5e6f", "title": "In Progress" },
    { "id": "col-m3k9x2-7a8b9c", "title": "Finished", "done": true }
  ],
  "cards": [
    {
      "id": "card-m3k9x3-0f1e2d",
      "column_id": "col-m3k9x2-1a2b3c",
      "title": "Ship it",
      "description": "Notes\n\n- [x] build\n- [ ] announce",
      "priority": "high",
      "due": "2026-12-31",
      "labels": ["release"],
      "order": 1.0,
      "created": "2026-12-23T18:00:00+06:00",
      "updated": "2026-12-23T18:00:00+06:00",
      "assignee": "MD Rahman",
      "subtasks": [{ "title": "Tag the release" }, { "title": "Post notes", "done": true }],
      "estimate_minutes": 90,
      "note_link": "Releases/v0.0.9"
    }
  ],
  "saved_views": [
    { "name": "Overdue", "due_filter": "overdue", "swimlane": "assignee" }
  ],
  "background": "tint-coral",
  "density": "comfortable"
}
```

Known fields are emitted first, in the order below; unknown fields
follow in sorted key order, so saving an unchanged board is byte-stable
and diffs stay minimal.

### Board

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `version` | integer | — | Schema version, currently `1` (v2 fields are additive; see above). |
| `title` | string | `""` | Board title. |
| `columns` | array | `[]` | Display order = array order. |
| `cards` | array | `[]` | Order in the file is not meaningful; see `order`. |
| `saved_views` | SavedView[] | `[]` (omitted) | Filter/grouping presets; see below. |
| `background` | string? | omitted | Preset id (`"tint-coral"`, `"gradient-dusk"`, …) or `"#hex"`. Unknown values preserved; rendering is theme-safe (never painted raw — see [todo-design.md](todo-design.md)). |
| `density` | string? | omitted | `"compact"` \| `"comfortable"` (omitted = comfortable). Unknown values preserved, rendered as comfortable. |

### Column

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `id` | string | — | Stable unique id (see below). |
| `title` | string | `""` | |
| `color` | string? | omitted | Free-form (`"#e5484d"`, theme name, …). Unknown values preserved verbatim. |
| `wip_limit` | integer? | omitted | Soft limit; exceeding it is a validation warning, never an error. |
| `collapsed` | bool | `false` (omitted) | UI state. |
| `done` | bool | `false` (omitted) | Cards entering a done column get `completed` stamped; leaving clears it. |
| `automation` | ColumnAutomation? | omitted | On-enter rules applied when a card lands in this column; see below. |

### Card

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `id` | string | — | Stable unique id. |
| `column_id` | string | — | Id of the owning column. |
| `title` | string | `""` | |
| `description` | string | `""` (omitted) | Markdown; `- [ ]` checklists are counted for progress. |
| `priority` | string | omitted (= none) | `low` \| `medium` \| `high` \| `urgent`. |
| `due` | string? | omitted | `YYYY-MM-DD`. |
| `labels` | string[] | `[]` (omitted) | |
| `color` | string? | omitted | Free-form, like column colour. |
| `order` | number | `0` | Fractional position within the column; smaller first. |
| `created` / `updated` | string | `""` | RFC 3339 with offset. |
| `completed` | string? | omitted | RFC 3339; set/cleared by done-column moves. |
| `archived` | bool | `false` (omitted) | Hidden from the board, kept in the file. |
| `assignee` | string? | omitted | Display name (one assignee per card). UI shows avatar initials: first letters of first/last word, max 2; a one-word name uses its first two letters. |
| `cover` | string? | omitted | `"#hex"` colour strip, or a vault-relative image path. A leading `#` means colour; anything else is a path. |
| `subtasks` | Subtask[] | `[]` (omitted) | Structured subtasks; progress combines these with description checklists. |
| `recurrence` | string? | omitted | `daily` \| `weekly` \| `monthly` \| `every:Nd` (N > 0). See below. |
| `blocked_by` | string[] | `[]` (omitted) | Ids of cards this card is blocked by. |
| `estimate_minutes` | integer? | omitted | Estimate in whole minutes (unsigned). |
| `tracked_seconds` | integer | `0` (omitted) | Accumulated tracked time in whole seconds (unsigned). |
| `timer_started` | string? | omitted | RFC 3339 start stamp while a timer is running; absent = timer stopped. |
| `start_date` | string? | omitted | `YYYY-MM-DD`; timeline start (`due` is the end). |
| `note_link` | string? | omitted | Linked note: vault-relative path or wikilink target. |
| `comments` | CardComment[] | `[]` (omitted) | Card comments, oldest first (e.g. from Trello import). |

### Sub-objects

`Subtask` (inside a card):

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `title` | string | `""` | |
| `done` | bool | `false` (omitted) | |

`CardComment` (inside a card): `author` (string?, omitted),
`text` (string), `created` (RFC 3339 string?, omitted). Unknown
keys round-trip.

`SavedView` (inside `saved_views`): a named filter + grouping preset.

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `name` | string | `""` | Preset label. |
| `query` | string | `""` (omitted) | Free text matched against title, description, labels, assignee, subtask titles, `note_link` and comments (author + text), case-insensitive substring. |
| `label` | string? | omitted | Exact label match, case-insensitive. |
| `due_filter` | string? | omitted | `overdue` \| `today` \| `week` (today through today+7, inclusive) \| `none` (no due date). `overdue` excludes completed cards. An unknown value applies no due filtering and is preserved verbatim. |
| `swimlane` | string? | omitted | Grouping: `label` (first label; `#name`, catch-all `No label` last) \| `priority` (Urgent → Low, none last) \| `assignee` (catch-all `Unassigned` last). Unknown values group by label and are preserved verbatim. |

`ColumnAutomation` (inside a column): applied once, when a card
**enters** the column — never retroactively on load, and not when the
automation itself is edited.

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `add_labels` | string[] | `[]` (omitted) | Added if not already present (case-insensitive de-dupe). |
| `remove_labels` | string[] | `[]` (omitted) | Removed after adding, so a label in both lists ends up removed. Case-insensitive. |
| `set_priority` | string? | omitted | A priority value (aliases like `p1`/`med` parse too; `"none"` clears the priority); an unrecognised value is ignored, the card's priority is left alone. |

Unknown keys inside a subtask, saved view or automation round-trip
verbatim, exactly like unknown keys at board/column/card level.

### Ordering

Cards sort by `order` within their column (ties: `created`, then `id`).
Moving a card assigns the midpoint of its new neighbours, so a move
rewrites one card, not the column — small diffs, and two people moving
different cards rarely conflict. If neighbours ever get too close to
split (gap ≤ 1e-9, after ~30 inserts into the same gap), the column's
orders are renormalised to 1, 2, 3, ….

### Ids

`new_id(prefix)` mints ids like `card-m3k9x2-7f4a1c9e02b8` from
millisecond time + a process counter + a splitmix64 mix (no extra
dependencies). Ids are opaque: never parse them, never reuse them.

## v2 field semantics

All of these are pure logic in `app/src/todo_v2.rs` (no GPUI, no IO),
shared by the board UI and tests.

- **Progress** combines both checklist kinds: `- [ ]` items in the
  markdown `description` plus structured `subtasks`, as one
  `(done, total)`; a card with neither has no progress to show.
- **Recurrence** needs a `due` date to advance from. Rules are trimmed
  and case-insensitive: `daily` (+1 day), `weekly` (+7), `monthly`
  (same day next month, clamped to the month's length —
  `2026-01-31` → `2026-02-28`), `every:Nd` (+N days, N > 0). An
  unknown rule or unparseable due date spawns nothing and is left in
  the file untouched. Completing a recurring card spawns the next
  occurrence **in the same column** with the advanced due date,
  copying title, description, priority, labels, colour, assignee,
  cover, estimate and the recurrence rule; subtasks are copied reset
  to not-done. `blocked_by`, `tracked_seconds`, `timer_started`,
  `start_date` and `note_link` are deliberately **not** copied — the
  new occurrence starts unblocked, untracked and unlinked, with a
  fresh id/timestamps and no `completed` stamp. Callers spawn
  **before** moving the completed card into a done column, or the
  next occurrence lands in the done column with it.
- **Dependencies.** A blocker is *open* while it is neither completed
  nor archived. Ids in `blocked_by` that name no card on the board
  are ignored for display/counts but preserved in the file (the
  target may reappear via sync/merge). Adding a dependency that
  would close a cycle — including a card blocking itself, and
  transitive cycles through other cards' `blocked_by` — is rejected
  at edit time; a cycle that arrives via hand-edit/merge still opens
  (it is data, not corruption).
- **Time.** `estimate_minutes` and `tracked_seconds` are unsigned
  integers; durations render as `45m`, `1h 20m`, `2h` (seconds are
  truncated to whole minutes for display). While `timer_started` is
  present the timer is running and the live total is
  `tracked_seconds` plus the elapsed time since that stamp; stopping
  folds the elapsed time into `tracked_seconds` and removes
  `timer_started`. A board saved mid-timer therefore resumes
  correctly after a restart, and two timers are just two cards with
  stamps — there is no board-level timer state.
- **Dates.** `start_date` + `due` make the timeline bar (start
  defaults to due, end defaults to start, so a card with only one of
  them is a one-day bar; cards with neither have no bar). The
  calendar buckets cards by `due` day-of-month. Archived cards are
  excluded from both. Writers emit real `YYYY-MM-DD` dates; readers
  treat the fields as strings (an invalid `due` is a `validate()`
  warning, never a parse error).
- **Cover.** `"#hex"` renders as a colour strip; any other value is
  a vault-relative image path rendered as the card cover. A missing
  or unreadable image must degrade to no cover (or the colour strip),
  never to a broken board — the path stays in the file.
- **Note link / backlinks.** `note_link` is a vault-relative path or
  wikilink target. A card counts as a backlink of a note when its
  `note_link` contains the note's title/path (case-insensitive) or
  its description contains `[[<target>`. Converting a card to a note
  emits `# title`, the description, a `## Subtasks` checklist,
  `From board: [[<board title>]]` and `Due: <date>` when set.
- **Saved views** are data, not UI state: applying one sets the
  board filter/grouping from `query`/`label`/`due_filter`/`swimlane`
  (matching rules in the table above) and changes nothing on disk
  until the view itself is edited.

## Templates and import

Built-in board templates (`template_board` in `todo_v2.rs`) create a
normal board — same format, fresh ids, no template marker left in the
file, so a templated board is indistinguishable from a hand-made one:

| Template | Columns (WIP limit) | Seed cards |
| --- | --- | --- |
| Sprint | Backlog → In Progress (3) → Review (2) → Done✓ | "First story", "Kickoff" |
| Personal | Today (5) → This Week → Someday → Done✓ | "Pick three priorities" |
| Content | Ideas → Drafting (3) → Editing (2) → Published✓ | "First post idea" |
| Study | To Learn → Practising (4) → Revision → Mastered✓ | "First topic" |
| Bug triage | Reported → Triaged → Fixing (3) → Verified✓ | "Example bug report" |

(✓ = `done` column.) An unrecognised template name falls back to
Sprint rather than erroring.

Importers are best-effort and one-way: they build a new board, they
never modify the source, and anything not listed below is not
carried over (no silent partial claims).

- **Trello JSON export** (`import_trello`): board `name`; open lists
  become columns in order (closed lists skipped; no open lists is an
  error, not an empty board); open cards keep title, `desc` →
  description, `due` → its `YYYY-MM-DD` date part, non-empty label
  names, and the **first** member as `assignee` (resolved through
  the export's `members` full names). `dueComplete` stamps
  `completed` with the import time — Trello does not export the
  original completion time, so it is not invented. Checklists
  become structured subtasks (`complete` items are done, `pos`
  order kept, the checklist name kept in each subtask's
  `checklist` extra key); `commentCard` actions become card
  `comments` (author from `memberCreator`, stamp from `date`,
  oldest first). Checklists/comments of closed cards are dropped
  with their card. Attachments, custom fields and covers are not
  imported.
- **Obsidian Kanban markdown** (`import_obsidian_kanban`): `## `
  headings become columns (a trailing card-count number is stripped;
  a heading containing "done"/"complete" becomes a `done` column;
  the `Archive` section is skipped). `- [ ]`, `- [x]` and plain
  `- ` items become cards (checked items stamp `completed` with the
  import time); an `@{YYYY-MM-DD}` token becomes `due` and `#label`
  tokens become labels, both removed from the title. Items
  indented under a card (≥2 spaces or a tab) become its subtasks
  (`- [x]` = done, deeper nesting flattens); other indented lines
  append to the card's description. An indented item with no card
  above it in the column still becomes a card. The
  `%% kanban:settings` block is ignored. No `## ` columns is an
  error. Invalid JSON / column-less input errors name the importer
  (`Trello import: …`, `Obsidian Kanban import: …`) and produce no
  board.

Plain board JSON (this format, e.g. a `mindvault todo export`) also
imports through the same parser, with the same preservation rules.

## Compatibility rules

- **Unknown fields round-trip.** Any extra key at board, column or card
  level — and inside a subtask, saved view or automation — is
  preserved verbatim through load → save (`extra` maps in the model).
  Numbers keep their value; `1.50` may re-emit as `1.5`.
- **v2 is additive over v1, in both directions.** Every v2 field is
  optional and omitted at its default (`saved_views: []`,
  `tracked_seconds: 0`, `subtasks: []`, absent `assignee`, …), and
  `version` stays `1`. A v1 file opens with no migration and saving
  it adds no v2 keys. An older build that predates a v2 field sees it
  as an unknown field and round-trips it verbatim through its `extra`
  map — including whole `saved_views`/`automation`/`subtasks`
  objects — so editing a v2 board in an old build does not strip v2
  data; the old build simply does not render or act on it.
- **Known fields with wrong types are corruption.** Leniency covers
  *unknown* keys and *unknown string values* (`background`,
  `density`, `recurrence`, `due_filter`, `swimlane`, automation
  `set_priority` — preserved or ignored as documented above), not
  wrong types for known fields: `"estimate_minutes": -5`,
  `"tracked_seconds": 1.5` or `"subtasks": "x"` fail the whole parse
  with a clear error, like any other structural corruption.
- **Newer versions open.** A file with `version` > 1 parses, keeps its
  version number on save (never silently downgraded), preserves unknown
  fields, and reports a validation warning.
- **Pre-version files migrate.** Missing/`0` version and missing fields
  are filled with defaults and stamped `version: 1`.
- **Unknown priorities are preserved.** A priority this build doesn't
  know (say `"critical"` from a future version) displays as *none* and
  the original value is kept in the card's `priority_unknown` field,
  re-emitted on save until a known priority is set. Unknown colours are
  free-form strings and are preserved as-is.
- **Corruption is all-or-nothing.** Invalid JSON, a non-object top
  level, a JSON file that isn't a board, or wrong field types produce a
  clear error (`todo board: invalid JSON at line …, column …`) and no
  partial board. Semantically odd but structurally valid boards
  (duplicate ids, cards pointing at missing columns, bad due dates, WIP
  over limit) open fine and surface through `validate()` warnings.
- **Atomic saves.** Writers must save `to_bytes()` via
  `save::atomic_write_bytes` (temp file + fsync + rename), so a crash
  mid-save leaves the previous board untouched.

## Search indexing

`TodoBoard::search_text()` returns the board title, column titles, and
every card's title, description, labels, assignee, subtask titles,
`note_link` and comments (author + text) as flat text for the vault
index, so board contents are findable like note text; the in-board
filter matches the same card fields. Markdown export carries title,
priority, due, labels, description checklist progress, the
description, subtasks (indented checklist items, so an Obsidian
Kanban re-import reads them back as subtasks) and comments; other
v2 fields are not in the markdown export yet — the JSON export is
the lossless one.

## CLI

```
mindvault todo list <file> [--json]           # columns + cards; --json = board JSON
mindvault todo new <file> [title...]          # create a board (refuses overwrite)
mindvault todo add <file> <column> <title...> # append a card
mindvault todo move <file> <card> <column>    # card/column by id, title, or substring
mindvault todo done <file> <card>             # move to the done column, stamp completed
mindvault todo export <file> [--md] [--output <file>] [--force]
```

The file path is relative to the current directory, else to the resolved
vault; no vault is required. All writes are atomic and preserve unknown
fields. Exit codes follow the CLI convention: 0 ok, 1 runtime error
(missing/corrupt board, unknown card/column), 2 usage error.
