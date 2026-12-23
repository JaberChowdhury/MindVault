# The `.todo` board format

A `.todo` file is one kanban-style board, stored as **plain UTF-8 JSON** —
pretty-printed (two-space indent), default-valued fields omitted, one
trailing newline. It is a normal vault file: it diffs, merges, greps and
syncs like a note, any text editor can open it, and `mindvault todo …`
inspects/edits it from the shell. The model and parser live in
`app/src/todo_format.rs`; this document is the spec they implement.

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
      "updated": "2026-12-23T18:00:00+06:00"
    }
  ]
}
```

Known fields are emitted first, in the order below; unknown fields
follow in sorted key order, so saving an unchanged board is byte-stable
and diffs stay minimal.

### Board

| Field | Type | Notes |
| --- | --- | --- |
| `version` | integer | Schema version, currently `1`. |
| `title` | string | Board title. |
| `columns` | array | Display order = array order. |
| `cards` | array | Order in the file is not meaningful; see `order`. |

### Column

| Field | Type | Default | Notes |
| --- | --- | --- | --- |
| `id` | string | — | Stable unique id (see below). |
| `title` | string | `""` | |
| `color` | string? | omitted | Free-form (`"#e5484d"`, theme name, …). Unknown values preserved verbatim. |
| `wip_limit` | integer? | omitted | Soft limit; exceeding it is a validation warning, never an error. |
| `collapsed` | bool | `false` (omitted) | UI state. |
| `done` | bool | `false` (omitted) | Cards entering a done column get `completed` stamped; leaving clears it. |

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

## Compatibility rules

- **Unknown fields round-trip.** Any extra key at board, column or card
  level is preserved verbatim through load → save (`extra` maps in the
  model). Numbers keep their value; `1.50` may re-emit as `1.5`.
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
every card's title, description and labels as flat text for the vault
index, so board contents are findable like note text.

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
