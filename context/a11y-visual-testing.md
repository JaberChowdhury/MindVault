# MCP/CLI visual testing via ui::automation (Wave 14)

## What exists

The `shot` example is the CLI visual-testing route. It mounts the
real `NotesApp` headless, and with `SHOT_A11Y=1` it also requests
the window's accessibility tree (`window.request_a11y_tree(true)`),
draws a frame, and writes `ui::automation::Snapshot` (every
control's role/name/value/toggled/selected/bounds) plus
`Snapshot::problems()` (unnamed actionable controls, broken tab
lists, untoggled switches) to `<shot-stem>.a11y.json` beside the PNG:

```sh
SHOT_GRAPH=global SHOT_GRAPH_HOVER=1 SHOT_A11Y=1 \
  cargo run -p markdown-editor --example shot -- /tmp/graph.png
# a11y: N controls, M problems -> /tmp/graph.a11y.json
SHOT_A11Y=1 SHOT_A11Y_STRICT=1 cargo run -p markdown-editor \
  --example shot -- /tmp/graph.png   # panics if M > 0 (CI gate)
```

Combine with the existing `SHOT_*` seeds (palette, settings tabs,
graph, tasks panel via `SHOT_TASKS=1`, …) to snapshot any surface.
`crates/ui/tests/automation.rs` covers the snapshot/act-by-name
machinery itself.

## What does not exist, honestly

The MCP server (`mindvault-mcp`) is a separate vault-only process:
it has no window, so it cannot snapshot or drive the GUI's
accessibility tree, and no MCP tool pretends to. An MCP client that
wants visual verification runs the shot route above (or reads the
`.a11y.json` it produced). A future in-app MCP bridge (the GUI
process serving its own tree over a local socket) is the real fix
if agent-driven GUI testing becomes a product need; it is not
claimed here.

First run (graph surface, Wave 14) found 2 unnamed text inputs
(graph filter, outline search — fixed with `with_label`) and 1
remaining problem: a zero-size `EmptyTabList` at the window top
(hidden tab bar). `SHOT_A11Y_STRICT=1` therefore still fails on
that surface until the empty tab list is removed or given tabs;
the report itself is the deliverable, the gate is opt-in.
